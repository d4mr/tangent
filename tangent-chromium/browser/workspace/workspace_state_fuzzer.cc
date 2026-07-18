// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_state.h"

#include <fuzzer/FuzzedDataProvider.h>
#include <stddef.h>
#include <stdint.h>

#include <array>
#include <string>

#include "base/check.h"
#include "base/check_op.h"

namespace tangent::workspace {
namespace {

constexpr size_t kPoolSize = 8;

SpaceId SpaceFor(size_t index) {
  return SpaceId("space-" + std::to_string(index % kPoolSize));
}

ViewportId ViewportFor(size_t index) {
  return ViewportId("viewport-" + std::to_string(index % kPoolSize));
}

ProfileKey ProfileFor(size_t index) {
  return ProfileKey("profile-" + std::to_string(index % 3));
}

TabId TabFor(size_t index) {
  return TabId("tab-" + std::to_string(index % kPoolSize));
}

void Audit(const WorkspaceState& state) {
  std::string error;
  CHECK(state.CheckInvariants(&error)) << error;
  const uint64_t revision = state.revision();
  const WorkspaceSnapshot before = state.Snapshot();
  CHECK(state.CheckInvariants(&error)) << error;
  CHECK(before == state.Snapshot());
  CHECK_EQ(revision, state.revision());
}

}  // namespace
}  // namespace tangent::workspace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t* data, size_t size) {
  using namespace tangent::workspace;
  FuzzedDataProvider provider(data, size);
  WorkspaceState state;

  size_t operations = 0;
  while (provider.remaining_bytes() && operations++ < 512) {
    const uint8_t opcode = provider.ConsumeIntegral<uint8_t>() % 15;
    const size_t a = provider.ConsumeIntegral<uint8_t>();
    const size_t b = provider.ConsumeIntegral<uint8_t>();
    const SpaceId space = SpaceFor(a);
    const ViewportId viewport = ViewportFor(b);

    switch (opcode) {
      case 0:
        state.AddSpace(space, ProfileFor(b));
        break;
      case 1:
        state.RemoveSpace(space);
        break;
      case 2:
        state.RebindSpaceProfile(space, ProfileFor(b));
        break;
      case 3: {
        const SpaceRecord* record = state.FindSpace(space);
        state.BindHost(space, record ? record->profile_key : ProfileFor(b),
                       HostHandle(1 + (a % 16)));
        break;
      }
      case 4:
        state.UnbindHost(space, HostHandle(1 + (b % 16)));
        break;
      case 5:
        state.RegisterViewport(viewport);
        break;
      case 6:
        state.UnregisterViewport(viewport);
        break;
      case 7:
        state.SetFocusedViewport(viewport);
        break;
      case 8:
        state.BeginSelection(viewport, space);
        break;
      case 9:
      case 10:
      case 11: {
        const ViewportRecord* record = state.FindViewport(viewport);
        if (!record || !record->pending) {
          break;
        }
        const SelectionToken token = record->pending->token;
        if (opcode == 9) {
          const SelectionStage stage = record->pending->stage;
          if (stage == SelectionStage::kLoadingProfile) {
            state.AdvanceSelection(token, SelectionStage::kEnsuringHost);
          } else if (stage == SelectionStage::kEnsuringHost) {
            state.AdvanceSelection(token, SelectionStage::kReadyToAttach);
          } else {
            state.CommitSelection(token);
          }
        } else if (opcode == 10) {
          state.FailSelection(token);
        } else {
          SelectionToken stale = token;
          stale.generation += 1 + (a % 7);
          state.AdvanceSelection(stale, SelectionStage::kReadyToAttach);
          state.CommitSelection(stale);
          state.FailSelection(stale);
        }
        break;
      }
      case 12: {
        // Supersede rapidly; the old token must become harmless.
        BeginSelectionResult old = state.BeginSelection(viewport, space);
        BeginSelectionResult current =
            state.BeginSelection(viewport, SpaceFor(a + 1));
        if (old.token) {
          state.AdvanceSelection(*old.token, SelectionStage::kEnsuringHost);
          state.CommitSelection(*old.token);
        }
        if (current.token && (b & 1)) {
          state.FailSelection(*current.token);
        }
        break;
      }
      case 13:
        state.Snapshot();
        break;
      case 14: {
        // Displayed-tab claim: set/clear a viewport's displayed tab and audit
        // that a granted claim is exclusive and derivable.
        const TabId tab = TabFor(a);
        if ((a & 3) == 0) {
          state.SetDisplayedTab(viewport, std::nullopt);
        } else {
          const Status status = state.SetDisplayedTab(viewport, tab);
          if (status == Status::kOk) {
            const ViewportRecord* claimant = state.DisplayingViewport(tab);
            CHECK(claimant && claimant->id == viewport);
          } else {
            CHECK(status == Status::kNotFound ||
                  status == Status::kInvalidStage ||
                  status == Status::kClaimedByOtherViewport);
          }
        }
        break;
      }
    }
    Audit(state);
  }
  Audit(state);
  return 0;
}
