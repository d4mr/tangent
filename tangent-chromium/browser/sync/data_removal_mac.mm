// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/sync/data_removal_mac.h"

#import <AppKit/AppKit.h>
#include <sys/mount.h>

#include <algorithm>
#include <optional>
#include <string_view>
#include <utility>

#include "base/files/file.h"
#include "base/files/file_enumerator.h"
#include "base/files/file_util.h"
#include "base/files/important_file_writer.h"
#include "base/json/json_reader.h"
#include "base/json/json_writer.h"
#include "base/logging.h"
#include "base/process/process.h"
#include "base/strings/sys_string_conversions.h"
#include "base/threading/platform_thread.h"
#include "base/time/time.h"
#include "base/values.h"
#include "chrome/common/chrome_constants.h"
#include "chrome/common/chrome_paths_internal.h"
#include "tangent/browser/webkit/tangent_content_engine_core.h"

namespace tangent::data_removal {
namespace {

constexpr char kRequestFile[] = "Tangent Removal";
constexpr std::string_view kConfirmedText = "confirmed\n";
constexpr std::string_view kSignedOutText = "signed out\n";
constexpr char kCrashFolder[] = "Crashpad";

// Writes and renames inside the folder reach the disk in this order.
bool Flush(const base::FilePath& folder) {
  base::File file(folder, base::File::FLAG_OPEN | base::File::FLAG_READ);
  return file.IsValid() && file.Flush();
}

bool WriteDurably(const base::FilePath& path, std::string_view text) {
  std::string written;
  return base::ImportantFileWriter::WriteFileAtomically(path, text) &&
         Flush(path.DirName()) && base::ReadFileToString(path, &written) &&
         written == text;
}

bool Keeps(const std::string& name) {
  return name == kRequestFile || name == chrome::kLocalStateFilename ||
         // This process holds these.
         name == chrome::kSingletonCookieFilename ||
         name == chrome::kSingletonLockFilename ||
         name == chrome::kSingletonSocketFilename;
}

// Everything in the folder goes, so it can't be a folder that people or other
// apps use too. --user-data-dir can name any.
bool IsOnlyForTangent(const base::FilePath& folder) {
  const base::FilePath real = base::MakeAbsoluteFilePath(folder);
  struct statfs volume;
  if (real.empty() || statfs(real.value().c_str(), &volume) != 0 ||
      real.value() == volume.f_mntonname) {
    return false;
  }
  std::vector<base::FilePath> others = {base::GetHomeDir()};
  for (NSSearchPathDirectory kind :
       {NSDesktopDirectory, NSDocumentDirectory, NSDownloadsDirectory,
        NSApplicationSupportDirectory, NSCachesDirectory, NSMoviesDirectory,
        NSMusicDirectory, NSPicturesDirectory, NSApplicationDirectory}) {
    for (NSString* path in NSSearchPathForDirectoriesInDomains(
             kind, NSUserDomainMask | NSLocalDomainMask, YES)) {
      others.emplace_back(base::SysNSStringToUTF8(path));
    }
  }
  return std::ranges::none_of(others, [&](const base::FilePath& path) {
    const base::FilePath other = base::MakeAbsoluteFilePath(path);
    return other == real || real.IsParent(other);
  });
}

// The crash handler is already running and needs its folders, but not the
// reports in them.
bool RemoveReports(const base::FilePath& folder) {
  bool gone = true;
  base::FileEnumerator files(
      folder, /*recursive=*/true,
      base::FileEnumerator::FILES | base::FileEnumerator::SHOW_SYM_LINKS,
      base::FilePath::StringType(),
      base::FileEnumerator::FolderSearchPolicy::MATCH_ONLY,
      base::FileEnumerator::ErrorPolicy::STOP_ENUMERATION);
  for (base::FilePath path = files.Next(); !path.empty(); path = files.Next()) {
    gone = base::DeleteFile(path) && gone;
  }
  return gone && files.GetError() == base::File::FILE_OK;
}

// True if there was nothing left to remove.
bool IsEmptied(const base::FilePath& folder) {
  bool empty = true;
  base::FileEnumerator entries(
      folder, /*recursive=*/false, base::FileEnumerator::NAMES_ONLY,
      base::FilePath::StringType(),
      base::FileEnumerator::FolderSearchPolicy::MATCH_ONLY,
      base::FileEnumerator::ErrorPolicy::STOP_ENUMERATION);
  for (base::FilePath path = entries.Next(); !path.empty();
       path = entries.Next()) {
    const std::string name = path.BaseName().value();
    if (Keeps(name)) {
      continue;
    }
    if (name == kCrashFolder && !base::IsLink(path) &&
        base::DirectoryExists(path)) {
      empty = RemoveReports(path) && empty;
      continue;
    }
    empty = false;
    if (!base::DeletePathRecursively(path)) {
      LOG(ERROR) << "tangent: couldn't remove " << path.BaseName();
    }
  }
  return empty && entries.GetError() == base::File::FILE_OK;
}

// WebKit keeps its stores elsewhere, and only Local State knows their IDs. So
// it goes last, and what's left of it is the list of stores to remove. The
// first window of this start does that (StartWebKitDataStores).
bool ReduceLocalState(const base::FilePath& folder) {
  const base::FilePath path = folder.Append(chrome::kLocalStateFilename);
  base::DictValue stores;
  std::string text;
  if (base::ReadFileToString(path, &text)) {
    const auto old = base::JSONReader::ReadDict(text, base::JSON_PARSE_RFC);
    const base::DictValue* table =
        old ? old->FindDictByDottedPath(webkit::kWebKitDataStoresPref)
            : nullptr;
    if (table) {
      for (const auto [profile, row] : *table) {
        base::DictValue one;
        one.Set(profile, row.Clone());
        if (webkit::MarkDataStoreDeleting(one, profile)) {
          stores.Merge(std::move(one));
        }
      }
    }
  }
  if (stores.empty()) {
    return base::DeleteFile(path);
  }
  base::DictValue rest;
  rest.SetByDottedPath(webkit::kWebKitDataStoresPref, std::move(stores));
  const std::optional<std::string> json = base::WriteJson(rest);
  return json && WriteDurably(path, *json);
}

bool ForgetPreferences(const std::string& domain) {
  if (domain.empty()) {
    return true;
  }
  NSString* name = base::SysUTF8ToNSString(domain);
  NSUserDefaults* defaults = NSUserDefaults.standardUserDefaults;
  [defaults removePersistentDomainForName:name];
  return [defaults persistentDomainForName:name].count == 0;
}

}  // namespace

Request Read(const base::FilePath& folder) {
  std::string text;
  if (!base::ReadFileToStringWithMaxSize(folder.Append(kRequestFile), &text,
                                         kSignedOutText.size())) {
    return Request::kNone;
  }
  return text == kSignedOutText   ? Request::kSignedOut
         : text == kConfirmedText ? Request::kConfirmed
                                  : Request::kNone;
}

bool Write(const base::FilePath& folder, Request request) {
  const base::FilePath path = folder.Append(kRequestFile);
  if (request == Request::kNone) {
    return base::DeleteFile(path) && Flush(folder);
  }
  return IsOnlyForTangent(folder) &&
         WriteDurably(path, request == Request::kSignedOut ? kSignedOutText
                                                           : kConfirmedText);
}

Elsewhere ElsewhereFor(const base::FilePath& folder) {
  Elsewhere elsewhere;
  base::FilePath cache;
  chrome::GetUserCacheDirectory(folder, &cache);
  if (cache != folder) {
    elsewhere.paths.push_back(cache);
  }
  // These are one per person, not per folder, so they go with the folder that
  // Tangent uses by itself.
  base::FilePath usual;
  if (chrome::GetDefaultUserDataDirectory(&usual) && folder == usual) {
    // tangent-ui/src/lib.rs, panic_log_path
    const base::FilePath logs = base::GetHomeDir().Append("Library/Logs");
    elsewhere.paths.push_back(logs.Append("tangent_ui_panic.log"));
    elsewhere.paths.push_back(logs.Append("tangent_ui_panic.log.1"));
    elsewhere.preferences =
        base::SysNSStringToUTF8(NSBundle.mainBundle.bundleIdentifier ?: @"");
  }
  return elsewhere;
}

bool Finish(const base::FilePath& folder, const Elsewhere& elsewhere) {
  if (Read(folder) != Request::kSignedOut) {
    return true;
  }
  // Helpers of the last process may still be closing their files.
  bool gone = IsEmptied(folder);
  for (int tries = 0; !gone && tries < 20; ++tries) {
    base::PlatformThread::Sleep(base::Milliseconds(100));
    gone = IsEmptied(folder);
  }
  for (const base::FilePath& path : elsewhere.paths) {
    gone = base::DeletePathRecursively(path) && gone;
  }
  return ForgetPreferences(elsewhere.preferences) && gone &&
         ReduceLocalState(folder) && Flush(folder) &&
         Write(folder, Request::kNone);
}

void FinishBeforeStart(const base::FilePath& folder) {
  while (!Finish(folder, ElsewhereFor(folder))) {
    // Starting now would mix new data with what the person wanted gone, and the
    // next start would remove both.
    NSAlert* alert = [[NSAlert alloc] init];
    alert.alertStyle = NSAlertStyleCritical;
    alert.messageText = @"Tangent couldn’t remove all data from this Mac.";
    alert.informativeText = [NSString
        stringWithFormat:@"You chose to remove it when you signed out. Some "
                         @"files in “%@” can’t be deleted. Check that you’re "
                         @"allowed to change them, then try again.",
                         base::SysUTF8ToNSString(folder.value())];
    [alert addButtonWithTitle:@"Try Again"];
    [alert addButtonWithTitle:@"Quit"];
    [NSApp activateIgnoringOtherApps:YES];
    if ([alert runModal] != NSAlertFirstButtonReturn) {
      base::Process::TerminateCurrentProcessImmediately(EXIT_FAILURE);
    }
  }
}

}  // namespace tangent::data_removal
