// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_tab_surfaces.h"

#include <memory>
#include <optional>
#include <vector>

#include "base/memory/raw_ptr.h"
#include "chrome/test/base/chrome_render_view_host_test_harness.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::surfaces {

namespace {

PermissionPromptFacts Prompt(std::string origin) {
  PermissionPromptFacts facts;
  facts.origin = std::move(origin);
  facts.requests.push_back({PermissionKind::kCamera, "Use your camera"});
  return facts;
}

class RecordingClient : public SurfaceClient {
 public:
  bool OnSurfaceAction(const SurfaceAnswer& answer) override {
    actions.push_back(answer.action);
    return accept;
  }

  std::vector<SurfaceAction> actions;
  bool accept = true;
};

// The adapter shape: owns its registration and, like a permission prompt
// whose request finalizes, destroys itself from inside the action.
class SelfDestroyingClient : public SurfaceClient {
 public:
  static SelfDestroyingClient* Create(content::WebContents* contents) {
    auto* client = new SelfDestroyingClient();
    client->surface_ =
        TangentTabSurfaces::Register(contents, client, Prompt("a.test"));
    return client;
  }

  SurfaceId id() const { return surface_.id(); }

  bool OnSurfaceAction(const SurfaceAnswer&) override {
    delete this;
    return true;
  }

 private:
  SelfDestroyingClient() = default;
  ~SelfDestroyingClient() override = default;

  ScopedSurface surface_;
};

class CountingObserver : public TangentTabSurfaces::Observer {
 public:
  CountingObserver() { TangentTabSurfaces::AddObserver(this); }
  ~CountingObserver() override { TangentTabSurfaces::RemoveObserver(this); }

  void OnTabSurfacesChanged(content::WebContents* contents) override {
    ++changes;
    last = contents;
  }

  int changes = 0;
  // Only compared. The destruction notification leaves it naming a contents
  // that is gone.
  raw_ptr<content::WebContents, DisableDanglingPtrDetection> last = nullptr;
};

using TangentTabSurfacesTest = ChromeRenderViewHostTestHarness;

TEST_F(TangentTabSurfacesTest, RegistrationLivesExactlyAsLongAsItsScope) {
  CountingObserver observer;
  RecordingClient client;
  std::optional<ScopedSurface> surface(
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test")));

  ASSERT_TRUE(surface->is_registered());
  std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(web_contents());
  ASSERT_EQ(live.size(), 1u);
  EXPECT_EQ(live[0].id, surface->id());
  EXPECT_EQ(std::get<PermissionPromptFacts>(live[0].facts).origin, "a.test");
  EXPECT_EQ(observer.changes, 1);
  EXPECT_EQ(observer.last, web_contents());

  surface.reset();
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(web_contents()).empty());
  EXPECT_EQ(observer.changes, 2);
}

TEST_F(TangentTabSurfacesTest, UpdateReplacesFactsInPlace) {
  CountingObserver observer;
  RecordingClient client;
  ScopedSurface surface =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
  surface.Update(Prompt("b.test"));

  std::vector<Surface> live = TangentTabSurfaces::SurfacesOf(web_contents());
  ASSERT_EQ(live.size(), 1u);
  EXPECT_EQ(live[0].id, surface.id());
  EXPECT_EQ(std::get<PermissionPromptFacts>(live[0].facts).origin, "b.test");
  EXPECT_EQ(observer.changes, 2);
}

TEST_F(TangentTabSurfacesTest, IdsAreNeverReused) {
  RecordingClient client;
  SurfaceId first;
  {
    ScopedSurface surface =
        TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
    first = surface.id();
  }
  ScopedSurface second =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
  EXPECT_NE(second.id(), first);
  EXPECT_GT(second.id().value(), first.value());
}

TEST_F(TangentTabSurfacesTest, DispatchRoutesToTheOwningClient) {
  RecordingClient client;
  ScopedSurface surface =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));

  EXPECT_TRUE(TangentTabSurfaces::Dispatch(web_contents(), surface.id(),
                                           SurfaceAction::kAllow));
  client.accept = false;
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(web_contents(), surface.id(),
                                            SurfaceAction::kAllowOnce));
  EXPECT_EQ(client.actions, (std::vector<SurfaceAction>{
                                SurfaceAction::kAllow,
                                SurfaceAction::kAllowOnce}));
}

TEST_F(TangentTabSurfacesTest, StaleForeignAndForgedIdsAreDropped) {
  RecordingClient client;
  SurfaceId stale;
  {
    ScopedSurface surface =
        TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
    stale = surface.id();
  }
  ScopedSurface live =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));

  EXPECT_FALSE(TangentTabSurfaces::Dispatch(web_contents(), stale,
                                            SurfaceAction::kAllow));
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(
      web_contents(), SurfaceId(0xffffffffffffffffull), SurfaceAction::kAllow));
  EXPECT_FALSE(
      TangentTabSurfaces::Dispatch(nullptr, live.id(), SurfaceAction::kAllow));

  // A different tab never answers for this one's surface.
  std::unique_ptr<content::WebContents> other = CreateTestWebContents();
  EXPECT_FALSE(TangentTabSurfaces::Dispatch(other.get(), live.id(),
                                            SurfaceAction::kAllow));
  EXPECT_TRUE(client.actions.empty());
}

TEST_F(TangentTabSurfacesTest, ClientMayDestroyItselfInsideDispatch) {
  SelfDestroyingClient* client = SelfDestroyingClient::Create(web_contents());
  const SurfaceId id = client->id();

  EXPECT_TRUE(
      TangentTabSurfaces::Dispatch(web_contents(), id, SurfaceAction::kDeny));
  EXPECT_TRUE(TangentTabSurfaces::SurfacesOf(web_contents()).empty());
  // The id is gone for good: a repeated answer is stale, not a crash.
  EXPECT_FALSE(
      TangentTabSurfaces::Dispatch(web_contents(), id, SurfaceAction::kDeny));
}

TEST_F(TangentTabSurfacesTest, ScopeOutlivingItsTabIsInert) {
  RecordingClient client;
  ScopedSurface surface =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
  DeleteContents();
  EXPECT_FALSE(surface.is_registered());
  surface.Update(Prompt("b.test"));  // No owner: a no-op, not a crash.
}

// A discard destroys a contents that may hold a live prompt. Windows must
// hear about it, or GPUI keeps a card for a tab that no longer exists.
TEST_F(TangentTabSurfacesTest, DestroyingATabWithSurfacesNotifiesObservers) {
  RecordingClient client;
  ScopedSurface surface =
      TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
  CountingObserver observer;
  DeleteContents();
  EXPECT_EQ(observer.changes, 1);
  observer.last = nullptr;  // Identity only: the contents is gone.
  EXPECT_FALSE(surface.is_registered());
}

TEST_F(TangentTabSurfacesTest, DestroyingATabWithoutSurfacesIsSilent) {
  RecordingClient client;
  {
    ScopedSurface surface =
        TangentTabSurfaces::Register(web_contents(), &client, Prompt("a.test"));
  }
  CountingObserver observer;
  DeleteContents();
  EXPECT_EQ(observer.changes, 0);
}

}  // namespace

}  // namespace tangent::surfaces
