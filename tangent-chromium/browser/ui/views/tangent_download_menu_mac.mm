// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/ui/views/tangent_downloads_controller.h"

#import <AppKit/AppKit.h>
#include <sys/stat.h>

#include "base/apple/foundation_util.h"
#include "base/functional/bind.h"
#include "base/notreached.h"
#include "base/strings/string_util.h"
#include "base/strings/sys_string_conversions.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/thread_pool.h"
#include "components/download/public/common/download_item.h"
#include "content/public/browser/download_manager.h"

namespace tangent {
namespace {

using Action = TangentDownloadsController::FileAction;
using Item = download::DownloadItem;

// History can outlive a file or record a cancelled transfer. Those rows
// still have a menu, but they never grant file access.
bool IsHistoryRow(Item* item) {
  return item && !item->IsTransient() && item->GetState() != Item::IN_PROGRESS;
}

bool IsCompleteFile(Item* item) {
  return item && item->GetState() == Item::COMPLETE && !item->IsTransient() &&
         !item->IsDangerous() && !item->IsInsecure() &&
         !item->GetTargetFilePath().empty();
}

// A DownloadItem can outlive its file. Never follow a replacement symlink,
// trash a directory, or apply a menu choice to a new file at the old path.
struct FileIdentity {
  dev_t device;
  ino_t inode;
  timespec birth;
  bool operator==(const FileIdentity& other) const {
    return device == other.device && inode == other.inode &&
           birth.tv_sec == other.birth.tv_sec &&
           birth.tv_nsec == other.birth.tv_nsec;
  }
};

std::optional<FileIdentity> Identify(const base::FilePath& path) {
  struct stat info;
  if (lstat(path.value().c_str(), &info) || !S_ISREG(info.st_mode)) {
    return std::nullopt;
  }
  return FileIdentity{info.st_dev, info.st_ino, info.st_birthtimespec};
}

NSSharingService* Service(Action action) {
  NSSharingServiceName name = NSSharingServiceNameSendViaAirDrop;
  if (action == Action::kMessages) {
    name = NSSharingServiceNameComposeMessage;
  } else if (action == Action::kMail) {
    name = NSSharingServiceNameComposeEmail;
  }
  return [NSSharingService sharingServiceNamed:name];
}

// Only macOS sees the file URL. The UI supplies neither a path nor a verb.
void Perform(const base::FilePath& path, Action action) {
  NSURL* url = base::apple::FilePathToNSURL(path);
  switch (action) {
    case Action::kCopy: {
      NSPasteboard* board = NSPasteboard.generalPasteboard;
      [board clearContents];
      [board writeObjects:@[ url ]];
      break;
    }
    case Action::kMessages:
    case Action::kMail:
    case Action::kAirDrop: {
      NSSharingService* service = Service(action);
      if ([service canPerformWithItems:@[ url ]]) {
        [service performWithItems:@[ url ]];
      }
      break;
    }
    case Action::kReveal:
      [NSWorkspace.sharedWorkspace activateFileViewerSelectingURLs:@[ url ]];
      break;
    default:
      NOTREACHED();
  }
}

bool Trash(const base::FilePath& path, FileIdentity original) {
  if (Identify(path) != original) {
    return false;
  }
  return [NSFileManager.defaultManager
        trashItemAtURL:base::apple::FilePathToNSURL(path)
      resultingItemURL:nullptr
                 error:nullptr];
}

}  // namespace

// RebindProfile retires the weak pointer even on a round trip to the
// original profile. IDs alone are neither global nor file identities.
struct TangentDownloadsController::FileTarget {
  base::WeakPtr<TangentDownloadsController> owner;
  uint32_t id;
  std::string guid;
  base::FilePath path;

  TangentDownloadsController* Resolve(bool needs_file) const {
    auto* manager = owner ? owner->download_manager() : nullptr;
    Item* row = manager ? manager->GetDownload(id) : nullptr;
    if (!IsHistoryRow(row) || (needs_file && !IsCompleteFile(row)) ||
        row->GetGuid() != guid ||
        row->GetTargetFilePath() != path) {
      return nullptr;
    }
    return owner.get();
  }

  static void Ready(FileTarget target,
                    base::OnceCallback<void(FileMenu)> ready,
                    std::optional<FileIdentity> file) {
    if (!target.Resolve(file.has_value())) {
      return;
    }
    const auto& path = target.path;
    FileMenu menu;
    if (file) {
      menu.file_available = true;
      NSURL* url = base::apple::FilePathToNSURL(path);
      std::string ext = path.FinalExtension();
      menu.copy_label = u"Copy File";
      if (ext.size() > 1 && ext.size() <= 9 && base::IsStringASCII(ext)) {
        menu.copy_label =
            u"Copy " + base::UTF8ToUTF16(base::ToUpperASCII(ext.substr(1)));
      }
      NSURL* app = [NSWorkspace.sharedWorkspace URLForApplicationToOpenURL:url];
      NSString* name = app.lastPathComponent.stringByDeletingPathExtension;
      menu.open_label =
          name.length ? u"Open in " + base::SysNSStringToUTF16(name) : u"Open with Default App";
      menu.messages = [Service(Action::kMessages) canPerformWithItems:@[ url ]];
      menu.mail = [Service(Action::kMail) canPerformWithItems:@[ url ]];
      menu.air_drop = [Service(Action::kAirDrop) canPerformWithItems:@[ url ]];
    }
    menu.execute = base::BindOnce(&Execute, std::move(target), file);
    std::move(ready).Run(std::move(menu));
  }

  static void Execute(FileTarget target,
                      std::optional<FileIdentity> file,
                      Action action) {
    auto* controller = target.Resolve(action != Action::kHide);
    if (!controller) {
      return;
    }
    if (action == Action::kHide) {
      controller->HandleDownloadsRemove(target.id);
      return;
    }
    if (!file) {
      return;
    }
    if (action == Action::kTrash) {
      base::ThreadPool::PostTaskAndReplyWithResult(
          FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
          base::BindOnce(&Trash, target.path, *file),
          base::BindOnce(&DidTrash, target));
      return;
    }
    base::ThreadPool::PostTaskAndReplyWithResult(
        FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
        base::BindOnce(&Identify, target.path),
        base::BindOnce(&PerformIfCurrent, target, *file, action));
  }

  static void DidTrash(FileTarget target, bool trashed) {
    if (auto* current = target.Resolve(true); current && trashed) {
      current->HandleDownloadsRemove(target.id);
    }
  }

  static void PerformIfCurrent(FileTarget target,
                               FileIdentity file,
                               Action action,
                               std::optional<FileIdentity> actual) {
    auto* current = target.Resolve(true);
    if (!current || actual != file) {
      return;
    }
    if (action == Action::kOpen) {
      current->HandleDownloadsOpen(target.id);
    } else {
      Perform(target.path, action);
    }
  }
};

void TangentDownloadsController::PrepareFileMenu(
    uint32_t id,
    base::OnceCallback<void(FileMenu)> ready) {
  auto* manager = download_manager();
  Item* item = manager ? manager->GetDownload(id) : nullptr;
  if (!IsHistoryRow(item)) {
    return;
  }
  FileTarget target{weak_factory_.GetWeakPtr(), id, item->GetGuid(),
                    item->GetTargetFilePath()};
  if (!IsCompleteFile(item)) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&FileTarget::Ready, std::move(target),
                                  std::move(ready), std::nullopt));
    return;
  }
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
      base::BindOnce(&Identify, target.path),
      base::BindOnce(&FileTarget::Ready, target, std::move(ready)));
}

}  // namespace tangent
