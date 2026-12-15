// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_state.h"

#include <fuzzer/FuzzedDataProvider.h>
#include <stddef.h>
#include <stdint.h>

#include <algorithm>
#include <array>
#include <optional>
#include <string>
#include <utility>
#include <vector>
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
  return ProfileKey("ca000000-0000-4000-8000-00000000000" + std::to_string(index % 3));
}

TabId TabFor(size_t index) {
  return TabId("tab-" + std::to_string(index % kPoolSize));
}

// The snapshot minus its revision: what an operation actually changed.
WorkspaceSnapshot Content(WorkspaceSnapshot snapshot) {
  snapshot.revision = 0;
  return snapshot;
}

// Every reducer validates before it mutates and bumps the revision exactly
// when it changes something. A rejected operation must leave the whole
// authority untouched; any operation must leave it valid.
void Audit(const WorkspaceState& state,
           const WorkspaceSnapshot& before,
           std::optional<Status> status,
           uint8_t opcode) {
  std::string error;
  CHECK(state.CheckInvariants(&error)) << "opcode " << int{opcode} << ": "
                                        << error;
  const WorkspaceSnapshot after = state.Snapshot();
  const bool changed = Content(after) != Content(before);
  if (status && *status != Status::kOk) {
    CHECK(after == before) << "opcode " << int{opcode}
                           << ": rejected operation mutated state, status="
                           << static_cast<int>(*status);
  }
  CHECK_EQ(after.revision != before.revision, changed)
      << "opcode " << int{opcode}
      << ": revision must move exactly when content changes";
}

std::optional<DisplayedPresentation> PresentationFor(size_t a, size_t b) {
  switch (b % 3) {
    case 0:
      return std::nullopt;
    case 1:
      return DisplayedTab{TabFor(a), /*is_favorite=*/(b & 4) != 0};
    default: {
      DisplayedSplit split;
      split.split_id = TabId("split-" + std::to_string(a % kPoolSize));
      const size_t count = 2 + (b / 3) % (kMaxSplitPanes - 1);
      for (size_t i = 0; i < count; ++i) {
        split.panes.push_back({TabFor(a + i), false});
      }
      split.active_pane = static_cast<int>(a % count);
      return split;
    }
  }
}

}  // namespace
}  // namespace tangent::workspace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t* data, size_t size) {
  using namespace tangent::workspace;
  FuzzedDataProvider provider(data, size);
  WorkspaceState state;

  size_t operations = 0;
  while (provider.remaining_bytes() && operations++ < 512) {
    const uint8_t opcode = provider.ConsumeIntegral<uint8_t>() % 24;
    const size_t a = provider.ConsumeIntegral<uint8_t>();
    const size_t b = provider.ConsumeIntegral<uint8_t>();
    const SpaceId space = SpaceFor(a);
    const ViewportId viewport = ViewportFor(b);
    const std::optional<HostHandle> host =
        (b & 1) ? std::make_optional(HostHandle(1 + (a % 16))) : std::nullopt;
    // A composite opcode audits each reducer step: `before` is re-taken at
    // every step boundary, because "revision moves iff content changes" is a
    // per-reducer law (two real changes may net to no content change).
    WorkspaceSnapshot before = state.Snapshot();
    // Set for every reducer that reports one; the audit then proves a
    // rejection left the authority untouched.
    std::optional<Status> status;

    switch (opcode) {
      case 0:
        status = state.CreateSpaceForViewport(
            SpaceSeed{space, ProfileFor(b),
                      "name-" + std::to_string(a % kPoolSize),
                      "phosphor:circle"},
            /*profile_exists=*/(a & 1) == 0, viewport, host);
        break;
      case 1:
        status = state.RemoveSpace(
            space, (b & 2) ? std::vector<ViewportId>{viewport}
                           : std::vector<ViewportId>{});
        break;
      case 2: {
        // The production rebind commit: the coordinator supplies the exact
        // set of viewports showing or targeting the space.
        std::vector<ViewportId> affected;
        for (const ViewportRecord& record : before.viewports) {
          if (record.committed_space_id == space ||
              (record.pending &&
               record.pending->token.target_space_id == space)) {
            affected.push_back(record.id);
          }
        }
        if ((a & 2) && !affected.empty()) {
          affected.pop_back();
        }
        std::vector<ViewportId> unverified;
        if ((b & 2) && !affected.empty()) {
          unverified.push_back(affected.front());
        }
        status = state.CommitRebindSpaceProfile(space, ProfileFor(b), host,
                                                affected, unverified);
        break;
      }
      case 3: {
        const SpaceRecord* record = state.FindSpace(space);
        status = state.BindHost(
            space, record ? record->profile_key : ProfileFor(b),
            HostHandle(1 + (a % 16)));
        break;
      }
      case 4:
        status = state.UnbindHost(space, HostHandle(1 + (b % 16)));
        break;
      case 5:
        status = state.RegisterViewport(viewport, /*sealed_ephemeral=*/a & 1);
        break;
      case 6:
        status = state.UnregisterViewport(viewport);
        break;
      case 7:
        status = state.SetFocusedViewport(viewport);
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
            status =
                state.AdvanceSelection(token, SelectionStage::kEnsuringHost);
          } else if (stage == SelectionStage::kEnsuringHost) {
            status =
                state.AdvanceSelection(token, SelectionStage::kReadyToAttach);
          } else {
            status = state.CommitSelectionWithPresentation(
                token, PresentationFor(a, b));
          }
        } else if (opcode == 10) {
          status = state.FailSelection(token);
        } else {
          SelectionToken stale = token;
          stale.generation += 1 + (a % 7);
          CHECK(state.AdvanceSelection(stale, SelectionStage::kReadyToAttach) !=
                Status::kOk);
          CHECK(state.CommitSelectionWithPresentation(
                    stale, PresentationFor(a, b)) != Status::kOk);
          CHECK(state.FailSelection(stale) != Status::kOk);
          CHECK(state.Snapshot() == before);
        }
        break;
      }
      case 12: {
        // Supersede rapidly; the old token must become harmless.
        BeginSelectionResult old = state.BeginSelection(viewport, space);
        BeginSelectionResult current =
            state.BeginSelection(viewport, SpaceFor(a + 1));
        if (old.token && current.token) {
          const WorkspaceSnapshot superseded = state.Snapshot();
          state.AdvanceSelection(*old.token, SelectionStage::kEnsuringHost);
          state.CommitSelectionWithPresentation(*old.token, std::nullopt);
          CHECK(state.Snapshot() == superseded);
        }
        if (current.token && (b & 1)) {
          Audit(state, before, std::nullopt, opcode);
          before = state.Snapshot();
          status = state.FailSelection(*current.token);
        }
        break;
      }
      case 13:
        status = state.DegradePresentationToLanding(viewport,
                                                    /*native_verified=*/a & 1);
        break;
      case 14: {
        // Displayed-tab claim: a granted claim is exclusive, derivable, and
        // mirrored into the per-space memory.
        const DisplayedTab tab{TabFor(a), /*is_favorite=*/(b & 4) != 0};
        if ((a & 3) == 0) {
          status = state.SetDisplayedTab(viewport, std::nullopt);
          break;
        }
        status = state.SetDisplayedTab(viewport, tab);
        if (*status == Status::kOk) {
          const SpaceRecord* committed = state.CommittedSpace(viewport);
          CHECK(committed);
          const ViewportRecord* claimant =
              state.DisplayingViewport(committed->profile_key, tab.tab_id);
          CHECK(claimant && claimant->id == viewport);
          const DisplayedTab* memory = state.LastDisplayedForSpace(
              viewport, committed->id);
          CHECK(memory && *memory == tab);
        }
        break;
      }
      case 15: {
        // Include invalid sizes, duplicate identities and invalid focus.
        // Every accepted member must belong exclusively to this viewport.
        DisplayedSplit split;
        split.split_id = TabId("split-" + std::to_string(a % kPoolSize));
        const size_t count = b % (kMaxSplitPanes + 2);
        for (size_t i = 0; i < count; ++i) {
          const size_t offset = (a & 8) && i == 1 ? 0 : i;
          split.panes.push_back({TabFor(a + offset), (b & (16 << i)) != 0});
        }
        split.active_pane = provider.ConsumeIntegralInRange<int>(-1, count);
        status = state.SetDisplayedPresentation(viewport, split);
        if (*status == Status::kOk) {
          const SpaceRecord* committed = state.CommittedSpace(viewport);
          CHECK(committed);
          for (const DisplayedTab& pane : split.panes) {
            const ViewportRecord* claimant =
                state.DisplayingViewport(committed->profile_key, pane.tab_id);
            CHECK(claimant && claimant->id == viewport);
          }
          const DisplayedTab* memory = state.LastDisplayedForSpace(
              viewport, committed->id);
          CHECK(memory && *memory == split.panes[split.active_pane]);
        }
        break;
      }
      case 16:
        status =
            state.RenameSpace(space, "renamed-" + std::to_string(b % kPoolSize));
        break;
      case 17:
        status = state.SetSpaceIcon(
            space, (b & 1) ? "phosphor:star" : "not-a-namespace:icon");
        break;
      case 18:
        status = state.SetSpaceTheme(
            space, {"#112233", (b & 1) ? "#abcdef" : "#445566"},
            static_cast<double>(a) / 255.0, b % 2,
            static_cast<double>(b % 5) / 4.0);
        break;
      case 19:
        status = state.ReorderSpace(space, b % (before.spaces.size() + 1));
        break;
      case 20:
        status = state.InitializeCatalog(
            {SpaceSeed{SpaceFor(a), ProfileFor(a), "hydrated-a",
                       "phosphor:circle"},
             SpaceSeed{SpaceFor(a + 1), ProfileFor(b), "hydrated-b",
                       "phosphor:square"}});
        break;
      case 21:
        status = state.ClearFocusedViewport(viewport);
        break;
      case 22: {
        // Claim transfer: take the claimant's whole presentation with the
        // selected pane active. The loser's derived overlay must then name
        // its remembered tab, now displayed by the winner.
        const TabId selected_id = TabFor(a);
        const SpaceRecord* winner_space = state.CommittedSpace(viewport);
        const ViewportRecord* claimant =
            winner_space
                ? state.DisplayingViewport(winner_space->profile_key,
                                           selected_id)
                : nullptr;
        if (!claimant || claimant->id == viewport || !claimant->displayed) {
          break;
        }
        const ViewportId loser = claimant->id;
        DisplayedPresentation presentation = *claimant->displayed;
        DisplayedTab selected{selected_id, false};
        for (const DisplayedTab* tab : claimant->all_displayed_tabs()) {
          if (tab->tab_id == selected_id) {
            selected = *tab;
          }
        }
        if (DisplayedSplit* split =
                std::get_if<DisplayedSplit>(&presentation)) {
          const auto it = std::ranges::find(split->panes, selected_id,
                                            &DisplayedTab::tab_id);
          CHECK(it != split->panes.end());
          split->active_pane = static_cast<int>(it - split->panes.begin());
        }
        status = state.TransferDisplayedPresentation(
            viewport, loser, selected, std::move(presentation));
        if (*status == Status::kOk) {
          const DisplayedTab* remote = state.RemoteActiveTab(loser);
          CHECK(remote);
          const ViewportRecord* displaying = state.DisplayingViewport(
              winner_space->profile_key, remote->tab_id);
          CHECK(displaying && displaying->id == viewport);
        }
        break;
      }
      case 23:
        status = state.CreateEphemeralSpaceForViewport(
            space, ProfileFor(b), viewport, HostHandle(1 + (a % 16)),
            PresentationFor(a, b));
        break;
    }
    Audit(state, before, status, opcode);
  }
  return 0;
}
