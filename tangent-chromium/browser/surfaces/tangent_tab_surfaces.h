// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#ifndef TANGENT_BROWSER_SURFACES_TANGENT_TAB_SURFACES_H_
#define TANGENT_BROWSER_SURFACES_TANGENT_TAB_SURFACES_H_

#include <map>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/observer_list_types.h"
#include "content/public/browser/web_contents_user_data.h"
#include "tangent/browser/surfaces/tangent_surface.h"

namespace tangent::surfaces {

class TangentTabSurfaces;

// RAII registration of one surface. Owned by the adapter that implements the
// Chromium view interface, so the surface exists exactly as long as the adapter
// does (docs/surfaces.md, "Rules").
class ScopedSurface {
 public:
  ScopedSurface();
  ScopedSurface(ScopedSurface&& other);
  ScopedSurface& operator=(ScopedSurface&& other);
  ScopedSurface(const ScopedSurface&) = delete;
  ScopedSurface& operator=(const ScopedSurface&) = delete;
  ~ScopedSurface();

  // Replaces this surface's facts (e.g. a prompt's request batch changed).
  void Update(SurfaceFacts facts);

  bool is_registered() const { return owner_ && id_.value() != 0; }
  SurfaceId id() const { return id_; }

 private:
  friend class TangentTabSurfaces;
  ScopedSurface(base::WeakPtr<TangentTabSurfaces> owner, SurfaceId id);
  void Reset();

  base::WeakPtr<TangentTabSurfaces> owner_;
  SurfaceId id_{0};
};

// The single owner of one tab's live surfaces. WebContentsUserData, so it
// moves with the contents through every transplant and dies with them.
class TangentTabSurfaces
    : public content::WebContentsUserData<TangentTabSurfaces> {
 public:
  // Window projections observe every tab: a change anywhere names its
  // contents, and each window decides from its own displayed set whether it
  // cares. Facts only; observers must not call back into Register/Dispatch.
  // `contents` is an identity to compare and is NEVER dereferenced: the last
  // notification comes from this object's destructor, while the WebContents
  // is already being destroyed.
  class Observer : public base::CheckedObserver {
   public:
    virtual void OnTabSurfacesChanged(content::WebContents* contents) = 0;
  };
  static void AddObserver(Observer* observer);
  static void RemoveObserver(Observer* observer);

  TangentTabSurfaces(const TangentTabSurfaces&) = delete;
  TangentTabSurfaces& operator=(const TangentTabSurfaces&) = delete;
  ~TangentTabSurfaces() override;

  // The only way a surface comes into existence.
  [[nodiscard]] static ScopedSurface Register(content::WebContents* contents,
                                              SurfaceClient* client,
                                              SurfaceFacts facts);

  // Live surfaces in registration order. Null contents or no surfaces: empty.
  static std::vector<Surface> SurfacesOf(content::WebContents* contents);

  static void Projected(content::WebContents* contents, SurfaceId id);

  // Routes a user action to the surface's adapter. Returns false for an id
  // this tab does not own (stale, foreign or forged — hostile input, never a
  // crash) or an action the adapter's kind rejects. The adapter may destroy
  // itself (and so unregister) before this returns.
  static bool Dispatch(content::WebContents* contents,
                       SurfaceId id,
                       const SurfaceAnswer& answer);

 private:
  friend class content::WebContentsUserData<TangentTabSurfaces>;
  friend class ScopedSurface;

  struct Entry {
    raw_ptr<SurfaceClient> client;
    SurfaceFacts facts;
  };

  explicit TangentTabSurfaces(content::WebContents* contents);

  void Update(SurfaceId id, SurfaceFacts facts);
  void Unregister(SurfaceId id);
  void NotifyChanged();

  // Ordered by id, and ids are minted monotonically: registration order.
  std::map<SurfaceId, Entry> entries_;

  base::WeakPtrFactory<TangentTabSurfaces> weak_factory_{this};

  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

}  // namespace tangent::surfaces

#endif  // TANGENT_BROWSER_SURFACES_TANGENT_TAB_SURFACES_H_
