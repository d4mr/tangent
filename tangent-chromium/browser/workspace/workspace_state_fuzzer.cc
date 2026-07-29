// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_state.h"

#include <fuzzer/FuzzedDataProvider.h>
#include <stddef.h>
#include <stdint.h>

#include <array>
#include <string>
#include <utility>
#include <variant>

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
    const uint8_t opcode = provider.ConsumeIntegral<uint8_t>() % 23;
    const size_t a = provider.ConsumeIntegral<uint8_t>();
    const size_t b = provider.ConsumeIntegral<uint8_t>();
    const SpaceId space = SpaceFor(a);
    const ViewportId viewport = ViewportFor(b);

    switch (opcode) {
      case 0:
        state.AddSpace(SpaceSeed{space, ProfileFor(b),
                                 "name-" + std::to_string(a % kPoolSize),
                                 "icon-" + std::to_string(b % kPoolSize)},
                       /*profile_exists=*/true);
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
      case 21:
        state.ClearFocusedViewport(viewport);
        break;
      case 22: {
        // Claim transfer: take the selected claimant's whole presentation,
        // make the selected pane active, and atomically install RemoteActive
        // at the loser. Invalid/uncommitted winners are ordinary rejections.
        const TabId selected_id = TabFor(a);
        const ViewportRecord* winner = state.FindViewport(viewport);
        const SpaceRecord* winner_space = state.CommittedSpace(viewport);
        const ViewportRecord* claimant =
            winner_space
                ? state.DisplayingViewport(winner_space->profile_key,
                                           selected_id)
                : nullptr;
        if (!claimant || !winner || claimant->id == viewport ||
            !claimant->displayed) {
          break;
        }
        const DisplayedTab* selected = nullptr;
        for (const DisplayedTab* tab : claimant->all_displayed_tabs()) {
          if (tab->tab_id == selected_id) {
            selected = tab;
          }
        }
        if (!selected) {
          break;
        }
        DisplayedPresentation presentation = *claimant->displayed;
        if (DisplayedSplit* split =
                std::get_if<DisplayedSplit>(&presentation)) {
          split->active_pane = split->panes[1].tab_id == selected_id ? 1 : 0;
        }
        const Status status = state.TransferDisplayedPresentation(
            viewport, claimant->id, *selected, std::move(presentation));
        CHECK(status == Status::kOk || status == Status::kNotFound ||
              status == Status::kInvalidStage ||
              status == Status::kClaimedByOtherViewport ||
              status == Status::kStaleRequest);
        break;
      }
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
        // Displayed-tab claim: set/clear a viewport's displayed tab (space
        // host or favorites-host instance) and audit that a granted claim is
        // exclusive, derivable, and mirrored into the per-space memory.
        const DisplayedTab tab{TabFor(a), /*is_favorite=*/(b & 4) != 0};
        if ((a & 3) == 0) {
          state.SetDisplayedTab(viewport, std::nullopt);
        } else {
          const Status status = state.SetDisplayedTab(viewport, tab);
          if (status == Status::kOk) {
            const SpaceRecord* committed = state.CommittedSpace(viewport);
            CHECK(committed);
            const ViewportRecord* claimant =
                state.DisplayingViewport(committed->profile_key, tab.tab_id);
            CHECK(claimant && claimant->id == viewport);
            const ViewportRecord* record = state.FindViewport(viewport);
            CHECK(record && record->committed_space_id);
            const DisplayedTab* memory = state.LastDisplayedForSpace(
                viewport, *record->committed_space_id);
            CHECK(memory && *memory == tab);
          } else {
            CHECK(status == Status::kNotFound ||
                  status == Status::kInvalidStage ||
                  status == Status::kClaimedByOtherViewport);
          }
        }
        break;
      }
      case 15: {
        // Split display: pane ids
        // may collide (duplicate rejection) and active_pane may be out of
        // range (bounds rejection). A granted split must claim BOTH panes
        // and mirror the ACTIVE pane into the per-space memory.
        DisplayedSplit split;
        split.split_id = TabId("split-" + std::to_string(a % kPoolSize));
        split.panes[0] = DisplayedTab{TabFor(a), /*is_favorite=*/(b & 4) != 0};
        split.panes[1] =
            DisplayedTab{TabFor(a + b), /*is_favorite=*/(b & 8) != 0};
        split.active_pane =
            static_cast<int>(provider.ConsumeIntegral<uint8_t>() % 3);
        const Status status = state.SetDisplayedSplit(viewport, split);
        if (status == Status::kOk) {
          const SpaceRecord* committed = state.CommittedSpace(viewport);
          CHECK(committed);
          for (const DisplayedTab& pane : split.panes) {
            const ViewportRecord* claimant =
                state.DisplayingViewport(committed->profile_key, pane.tab_id);
            CHECK(claimant && claimant->id == viewport);
          }
          const ViewportRecord* record = state.FindViewport(viewport);
          CHECK(record && record->committed_space_id);
          const DisplayedTab* memory = state.LastDisplayedForSpace(
              viewport, *record->committed_space_id);
          CHECK(memory && *memory == split.panes[split.active_pane]);
        } else {
          CHECK(status == Status::kNotFound ||
                status == Status::kInvalidArgument ||
                status == Status::kInvalidStage ||
                status == Status::kClaimedByOtherViewport);
        }
        break;
      }
      case 16:
        state.RenameSpace(space, "renamed-" + std::to_string(b % kPoolSize));
        break;
      case 17:
        state.SetSpaceIcon(space, "icon-" + std::to_string(b % kPoolSize));
        break;
      case 18:
        state.SetSpaceTheme(space, {"#112233", (b & 1) ? "#abcdef" : "#445566"},
                            static_cast<double>(a) / 255.0, b % 2,
                            static_cast<double>(b) / 255.0,
                            static_cast<double>(a % 7) / 6.0,
                            static_cast<double>(b % 5) / 4.0);
        break;
      case 19: {
        const WorkspaceSnapshot snapshot = state.Snapshot();
        if (!snapshot.spaces.empty()) {
          state.ReorderSpace(space, b % snapshot.spaces.size());
        }
        break;
      }
      case 20:
        state.InitializeCatalog(
            {SpaceSeed{SpaceFor(a), ProfileFor(a), "hydrated-a", "a"},
             SpaceSeed{SpaceFor(a + 1), ProfileFor(b), "hydrated-b", "b"}});
        break;
    }
    Audit(state);
  }
  Audit(state);
  return 0;
}
