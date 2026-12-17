// Copyright 2026 The Tangent Authors

#include "tangent/browser/test/sync_web_store.h"

namespace tangent::presentation_test {

StoreEvents::StoreEvents() = default;
StoreEvents::~StoreEvents() = default;

StoreWrites::StoreWrites(Profile* profile, const char* file) {
  base::ScopedAllowBlockingForTesting allow;
  auto path = profile->GetPath().AppendASCII(file);
  Watch(path);
  Watch(base::FilePath(path.value() + "-wal"));
  CHECK(!sources_.empty());
}
StoreWrites::~StoreWrites() {
  for (auto source : sources_)
    dispatch_source_cancel(source);
}

WebRows::WebRows(Profile* profile, Kind kind)
    : service_(WebDataServiceFactory::GetAutofillWebDataForProfile(
          profile,
          ServiceAccessType::IMPLICIT_ACCESS)),
      forms_(kind == Kind::kForms),
      writes_(profile, "Web Data") {}

WebRows::~WebRows() = default;

}  // namespace tangent::presentation_test
