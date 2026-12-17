// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

#include <utility>

#include "base/check.h"
#include "base/logging.h"
#include "base/no_destructor.h"
#include "base/observer_list.h"
#include "content/public/browser/browser_thread.h"
#include "content/public/browser/web_contents.h"

namespace tangent::surfaces {

namespace {

base::ObserverList<TangentTabSurfaces::Observer>& Observers() {
  static base::NoDestructor<base::ObserverList<TangentTabSurfaces::Observer>>
      observers;
  return *observers;
}

}  // namespace

// ---- ScopedSurface ---------------------------------------------------------

ScopedSurface::ScopedSurface() = default;

ScopedSurface::ScopedSurface(base::WeakPtr<TangentTabSurfaces> owner,
                             SurfaceId id)
    : owner_(std::move(owner)), id_(id) {}

ScopedSurface::ScopedSurface(ScopedSurface&& other)
    : owner_(std::move(other.owner_)), id_(std::exchange(other.id_, {})) {}

ScopedSurface& ScopedSurface::operator=(ScopedSurface&& other) {
  if (this != &other) {
    Reset();
    owner_ = std::move(other.owner_);
    id_ = std::exchange(other.id_, {});
  }
  return *this;
}

ScopedSurface::~ScopedSurface() {
  Reset();
}

void ScopedSurface::Update(SurfaceFacts facts) {
  if (owner_) {
    owner_->Update(id_, std::move(facts));
  }
}

void ScopedSurface::Reset() {
  if (owner_) {
    owner_->Unregister(id_);
  }
  owner_.reset();
  id_ = SurfaceId(0);
}

// ---- TangentTabSurfaces ----------------------------------------------------

TangentTabSurfaces::TangentTabSurfaces(content::WebContents* contents)
    : content::WebContentsUserData<TangentTabSurfaces>(*contents) {}

TangentTabSurfaces::~TangentTabSurfaces() {
  if (entries_.empty()) {
    return;
  }
  // Disarm every ScopedSurface first: an observer's refresh could otherwise
  // reach Unregister for an entry this destructor already dropped.
  weak_factory_.InvalidateWeakPtrs();
  entries_.clear();
  NotifyChanged();
}

// static
void TangentTabSurfaces::AddObserver(Observer* observer) {
  Observers().AddObserver(observer);
}

// static
void TangentTabSurfaces::RemoveObserver(Observer* observer) {
  Observers().RemoveObserver(observer);
}

// static
ScopedSurface TangentTabSurfaces::Register(content::WebContents* contents,
                                           SurfaceClient* client,
                                           SurfaceFacts facts) {
  CHECK(contents);
  CHECK(client);
  TangentTabSurfaces* self = GetOrCreateForWebContents(contents);
  DCHECK_CURRENTLY_ON(content::BrowserThread::UI);
  static uint64_t next = 0;
  const SurfaceId id(++next);
  self->entries_.emplace(id, Entry{client, std::move(facts)});
  self->NotifyChanged();
  return ScopedSurface(self->weak_factory_.GetWeakPtr(), id);
}

// static
std::vector<Surface> TangentTabSurfaces::SurfacesOf(
    content::WebContents* contents) {
  std::vector<Surface> surfaces;
  TangentTabSurfaces* self = contents ? FromWebContents(contents) : nullptr;
  if (!self) {
    return surfaces;
  }
  surfaces.reserve(self->entries_.size());
  for (const auto& [id, entry] : self->entries_) {
    surfaces.push_back(Surface{id, entry.facts});
  }
  return surfaces;
}

// static
void TangentTabSurfaces::Projected(content::WebContents* contents, SurfaceId id) {
  auto* self = contents ? FromWebContents(contents) : nullptr;
  if (!self) {
    return;
  }
  auto it = self->entries_.find(id);
  if (it != self->entries_.end()) {
    it->second.client->OnProjected();
  }
}

// static
bool TangentTabSurfaces::Dispatch(content::WebContents* contents,
                                  SurfaceId id,
                                  const SurfaceAnswer& answer) {
  TangentTabSurfaces* self = contents ? FromWebContents(contents) : nullptr;
  if (!self) {
    return false;
  }
  auto it = self->entries_.find(id);
  if (it == self->entries_.end()) {
    VLOG(1) << "tangent-surfaces: action for unknown surface " << id.value();
    return false;
  }
  // The client may finalize its Chromium request and destroy itself (and so
  // erase `it`) inside this call; nothing below may touch the entry.
  return it->second.client->OnSurfaceAction(answer);
}

void TangentTabSurfaces::Update(SurfaceId id, SurfaceFacts facts) {
  auto it = entries_.find(id);
  CHECK(it != entries_.end());  // Only a live ScopedSurface can reach here.
  it->second.facts = std::move(facts);
  NotifyChanged();
}

void TangentTabSurfaces::Unregister(SurfaceId id) {
  const size_t erased = entries_.erase(id);
  CHECK_EQ(erased, 1u);  // Only a live ScopedSurface can reach here.
  NotifyChanged();
}

void TangentTabSurfaces::NotifyChanged() {
  for (Observer& observer : Observers()) {
    observer.OnTabSurfacesChanged(&GetWebContents());
  }
}

WEB_CONTENTS_USER_DATA_KEY_IMPL(TangentTabSurfaces);

}  // namespace tangent::surfaces
