// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/safe_storage/safe_storage_guard.h"

#import <AppKit/AppKit.h>
#include <Security/Security.h>
#include <errno.h>
#include <sys/stat.h>

#include <atomic>
#include <utility>

#include "base/command_line.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/path_service.h"
#include "base/process/process.h"
#include "base/strings/sys_string_conversions.h"
#include "base/task/single_thread_task_runner.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths.h"
#include "chrome/common/chrome_switches.h"
#include "components/os_crypt/async/browser/keychain_key_provider.h"
#include "components/os_crypt/common/keychain_password_mac.h"
#include "components/os_crypt/common/os_crypt_switches.h"
#include "components/webdata/common/webdata_constants.h"

namespace tangent::safe_storage {

namespace {

// Browser UI sequence only. Both callbacks hold weak receivers. An
// interactive retry belongs to the provider, never to the window.
struct FirstRun {
  base::OnceClosure show;
  base::OnceClosure retry;
};

FirstRun& Pending() {
  static base::NoDestructor<FirstRun> pending;
  return *pending;
}

void NotifyIfNeeded() {
  if (Pending().retry && Pending().show) {
    base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, std::move(Pending().show));
  }
}

// Password database filenames from components/password_manager (kept as local
// literals to avoid pulling the whole password_manager target into early boot).
constexpr base::FilePath::CharType kLoginDataForProfileFileName[] =
    FILE_PATH_LITERAL("Login Data");
constexpr base::FilePath::CharType kLoginDataForAccountFileName[] =
    FILE_PATH_LITERAL("Login Data For Account");

// From chrome/common/mac/app_mode_common.h in the app_mode_app_support target.
constexpr base::FilePath::CharType kRunningChromeVersionSymlinkName[] =
    FILE_PATH_LITERAL("RunningChromeVersion");

std::atomic<bool> g_fresh_user_data_dir{false};
std::atomic<bool> g_start_over_token{false};

enum class Presence { kAbsent, kPresent, kUnknown };

Presence ProbePath(const base::FilePath& path) {
  struct stat info;
  if (lstat(path.value().c_str(), &info) != 0) {
    return errno == ENOENT ? Presence::kAbsent : Presence::kUnknown;
  }
  if (stat(path.value().c_str(), &info) != 0) {
    return Presence::kUnknown;
  }
  return Presence::kPresent;
}

struct ProfileMarker {
  base::FilePath::StringViewType subdir;
  base::FilePath::StringViewType filename;
};

Presence ProbeMarker(const base::FilePath& root, const ProfileMarker& marker) {
  base::FilePath path = root;
  if (!marker.subdir.empty()) {
    path = path.Append(marker.subdir);
    const Presence dir_presence = ProbePath(path);
    if (dir_presence != Presence::kPresent) {
      return dir_presence;
    }
  }
  path = path.Append(marker.filename);
  return ProbePath(path);
}

bool SurelyHoldsNoProfileData(const base::FilePath& profile_dir) {
  const ProfileMarker kMarkers[] = {
      {{}, chrome::kPreferencesFilename},
      {{}, chrome::kSecurePreferencesFilename},
      {{}, chrome::kCookieFilename},
      {chrome::kNetworkDataDirname, chrome::kCookieFilename},
      {{}, kLoginDataForProfileFileName},
      {{}, kLoginDataForAccountFileName},
      {{}, kWebDataFilename},
  };
  for (const ProfileMarker& marker : kMarkers) {
    if (ProbeMarker(profile_dir, marker) != Presence::kAbsent) {
      return false;
    }
  }
  return true;
}

bool KeyCreationAllowed() {
  return g_fresh_user_data_dir.load(std::memory_order_acquire) ||
         g_start_over_token.exchange(false, std::memory_order_acq_rel);
}

base::FilePath ResolveUserDataDir() {
  base::FilePath dir;
  if (base::PathService::Get(chrome::DIR_USER_DATA, &dir) && !dir.empty()) {
    return dir;
  }
  const base::CommandLine* cmd = base::CommandLine::ForCurrentProcess();
  return cmd ? cmd->GetSwitchValuePath(switches::kUserDataDir)
             : base::FilePath();
}

void ShowKeyUnreadableAlert(OSStatus status, base::OnceClosure retry) {
  const KeyProblem problem = ClassifyKeyProblem(status);
  const bool missing = problem == KeyProblem::kMissing;

  NSString* item = base::SysUTF8ToNSString(KeychainPassword::GetServiceName());
  NSAlert* alert = [[NSAlert alloc] init];
  alert.alertStyle = NSAlertStyleCritical;

  switch (problem) {
    case KeyProblem::kMissing: {
      alert.messageText = @"Tangent can’t find its Safe Storage key.";
      alert.informativeText =
          @"Your saved passwords and cookies are protected by a key in your "
          @"login keychain, and Tangent couldn’t find it. Quit and reopen "
          @"Tangent after restoring your keychain, or start over with a new "
          @"key. Starting over makes existing saved passwords and cookies "
          @"unrecoverable.";
      [alert addButtonWithTitle:@"Quit"];
      NSButton* start_over =
          [alert addButtonWithTitle:@"Start Over with a New Key"];
      start_over.hasDestructiveAction = YES;
      break;
    }
    case KeyProblem::kLocked:
      alert.messageText = @"Tangent can’t open its Safe Storage key.";
      alert.informativeText = [NSString stringWithFormat:
          @"Your saved passwords and cookies are protected by a key in your "
          @"login keychain, and macOS denied access. Unlock your login "
          @"keychain or allow Tangent to use “%@” in "
          @"Keychain Access, then choose Try Again.", item];
      [alert addButtonWithTitle:@"Quit"];
      [alert addButtonWithTitle:@"Try Again"];
      break;
    case KeyProblem::kEntitlement:
      alert.messageText = @"This copy of Tangent can’t use your keychain.";
      alert.informativeText =
          @"Tangent stores the key for your saved passwords and cookies in "
          @"your login keychain, and this build isn’t permitted to access it. "
          @"Reinstall Tangent and try again.";
      [alert addButtonWithTitle:@"Quit"];
      [alert addButtonWithTitle:@"Try Again"];
      break;
    case KeyProblem::kDamaged:
      alert.messageText = @"Tangent’s Safe Storage key is damaged.";
      alert.informativeText = [NSString stringWithFormat:
          @"Your saved passwords and cookies are protected by a key in your "
          @"login keychain that can’t be read. Restore your login keychain "
          @"from a backup, or remove “%@” in Keychain Access "
          @"and choose Try Again (existing saved passwords and cookies won’t "
          @"be recoverable if removed).", item];
      [alert addButtonWithTitle:@"Quit"];
      [alert addButtonWithTitle:@"Try Again"];
      break;
    case KeyProblem::kOther:
      alert.messageText = @"Tangent couldn’t open its Safe Storage key.";
      alert.informativeText =
          @"Your saved passwords and cookies are protected by a key in your "
          @"login keychain, and Tangent couldn’t open it just now. Choose Try "
          @"Again, or quit and reopen Tangent later.";
      [alert addButtonWithTitle:@"Quit"];
      [alert addButtonWithTitle:@"Try Again"];
      break;
  }

  LOG(ERROR) << "[tangent] Safe Storage key unreadable (OSStatus=" << status
             << "); prompting user before allowing data access.";

  const NSModalResponse response = [alert runModal];
  if (response != NSAlertSecondButtonReturn) {
    LOG(ERROR) << "[tangent] Safe Storage key unreadable: quitting.";
    base::Process::TerminateCurrentProcessImmediately(EXIT_FAILURE);
  }

  LOG(WARNING) << "[tangent] Safe Storage key unreadable: "
               << (missing ? "starting over with a new key" : "retrying");
  if (missing) {
    g_start_over_token.store(true, std::memory_order_release);
  }
  std::move(retry).Run();
}

void HandleSafeStorageUnreadable(OSStatus status, base::OnceClosure retry) {
  base::SingleThreadTaskRunner::GetCurrentDefault()->PostTask(
      FROM_HERE,
      base::BindOnce(&ShowKeyUnreadableAlert, status, std::move(retry)));
}

}  // namespace

void ConfigureForOnboarding(os_crypt_async::KeychainKeyProvider& provider) {
  Pending() = {};
  provider.ExplainBeforeInteraction(base::BindOnce([](base::OnceClosure retry) {
    Pending().retry = std::move(retry);
    NotifyIfNeeded();
  }));
}

void WhenInteractionRequired(base::OnceClosure show) {
  Pending().show = std::move(show);
  NotifyIfNeeded();
}

void ContinueAfterExplanation() {
  if (Pending().retry) {
    std::move(Pending().retry).Run();
  }
}

KeyProblem ClassifyKeyProblem(OSStatus status) {
  switch (status) {
    case errSecItemNotFound:
      return KeyProblem::kMissing;
    case errSecAuthFailed:
    case errSecUserCanceled:
    case errSecInteractionNotAllowed:
    case errSecInteractionRequired:
    case errSecNoAccessForItem:
      return KeyProblem::kLocked;
    case errSecMissingEntitlement:
      return KeyProblem::kEntitlement;
    case errSecDecode:
      return KeyProblem::kDamaged;
    default:
      return KeyProblem::kOther;
  }
}

bool IsFreshUserDataDir(const base::FilePath& user_data_dir) {
  if (user_data_dir.empty()) {
    return false;
  }
  switch (ProbePath(user_data_dir)) {
    case Presence::kAbsent:
      return true;
    case Presence::kUnknown:
      return false;
    case Presence::kPresent:
      break;
  }
  if (ProbeMarker(user_data_dir, {{}, chrome::kLocalStateFilename}) !=
      Presence::kAbsent) {
    return false;
  }

  base::FileEnumerator entries(
      user_data_dir, /*recursive=*/false, base::FileEnumerator::NAMES_ONLY,
      FILE_PATH_LITERAL(""),
      base::FileEnumerator::FolderSearchPolicy::MATCH_ONLY,
      base::FileEnumerator::ErrorPolicy::STOP_ENUMERATION);
  for (base::FilePath entry = entries.Next(); !entry.empty();
       entry = entries.Next()) {
    struct stat info;
    if (stat(entry.value().c_str(), &info) != 0) {
      if (errno != ENOENT) {
        return false;
      }
      if (lstat(entry.value().c_str(), &info) != 0) {
        if (errno == ENOENT) {
          continue;  // The entry vanished during enumeration.
        }
        return false;
      }
      // Chromium can create dangling process symlinks before first launch
      // reaches this guard. Other dangling links could hide profile data.
      const auto name = entry.BaseName().value();
      if (!S_ISLNK(info.st_mode) ||
          (name != chrome::kSingletonLockFilename &&
           name != chrome::kSingletonCookieFilename &&
           name != chrome::kSingletonSocketFilename &&
           name != kRunningChromeVersionSymlinkName)) {
        return false;
      }
      continue;
    }
    if (S_ISDIR(info.st_mode) && !SurelyHoldsNoProfileData(entry)) {
      return false;
    }
  }
  const base::File::Error error = entries.GetError();
  return error == base::File::FILE_OK ||
         error == base::File::FILE_ERROR_NOT_FOUND;
}

void InstallSafeStorageGuard() {
  g_start_over_token.store(false, std::memory_order_release);
  g_fresh_user_data_dir.store(IsFreshUserDataDir(ResolveUserDataDir()),
                              std::memory_order_release);

  KeychainPassword::SetKeyCreationAllowedCallback(
      base::BindRepeating(&KeyCreationAllowed));

  const base::CommandLine* cmd = base::CommandLine::ForCurrentProcess();
  if (cmd && cmd->HasSwitch(os_crypt::switches::kUseMockKeychain)) {
    os_crypt_async::SetSafeStorageUnreadableHandler(base::NullCallback());
    return;
  }

  os_crypt_async::SetSafeStorageUnreadableHandler(
      base::BindRepeating(&HandleSafeStorageUnreadable));
}

void ResetSafeStorageGuardForTesting(bool fresh_user_data_dir) {
  g_start_over_token.store(false, std::memory_order_release);
  g_fresh_user_data_dir.store(fresh_user_data_dir, std::memory_order_release);
  KeychainPassword::SetKeyCreationAllowedCallback(
      base::BindRepeating(&KeyCreationAllowed));
}

bool IsKeyCreationAllowedForTesting() {
  return KeyCreationAllowed();
}

void GrantOneTimeStartOverForTesting() {
  g_start_over_token.store(true, std::memory_order_release);
}

}  // namespace tangent::safe_storage
