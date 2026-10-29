// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/reading_list/reading_list_bridge.h"

#include <utility>

#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/reading_list/reading_list_model_factory.h"

namespace tangent {

ReadingListBridge::ReadingListBridge(Profile* profile,
                                     ChangedClosure on_changed)
    : on_changed_(std::move(on_changed)) {
  ReadingListModel* model =
      profile ? ReadingListModelFactory::GetForBrowserContext(profile)
              : nullptr;
  if (!model) {
    return;
  }
  observation_.Observe(model);
  // AddObserver does NOT replay ReadingListModelLoaded, so cover the
  // already-loaded case (e.g. a second window opened after the store loaded).
  if (model->loaded() && on_changed_) {
    on_changed_.Run();
  }
}

ReadingListBridge::~ReadingListBridge() = default;

void ReadingListBridge::ReadingListModelLoaded(const ReadingListModel* model) {
  if (on_changed_) {
    on_changed_.Run();
  }
}

void ReadingListBridge::ReadingListDidApplyChanges(ReadingListModel* model) {
  if (on_changed_) {
    on_changed_.Run();
  }
}

void ReadingListBridge::ReadingListModelBeingShutdown(
    const ReadingListModel* model) {
  observation_.Reset();
}

}  // namespace tangent
