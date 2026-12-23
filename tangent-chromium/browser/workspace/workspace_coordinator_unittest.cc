// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/workspace_coordinator.h"

#include <algorithm>
#include <cmath>
#include <deque>
#include <functional>
#include <map>
#include <optional>
#include <random>
#include <set>
#include <string>
#include <utility>
#include <variant>
#include <vector>

#include "base/check.h"
#include "base/files/scoped_temp_dir.h"
#include "base/functional/bind.h"
#include "base/functional/callback.h"
#include "base/memory/raw_ptr.h"
#include "tangent/browser/spaces/space_registry.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent::workspace {
namespace {

SpaceId Space(int value) { return SpaceId("space-" + std::to_string(value)); }

ViewportId Viewport(int value) {
  return ViewportId("viewport-" + std::to_string(value));
}

ProfileKey Profile(int value) {
  return ProfileKey("ca000000-0000-4000-8000-00000000000" + std::to_string(value));
}

TabId Tab(int value) { return TabId("tab-" + std::to_string(value)); }

TabTarget Target(int tab, int profile = 1) {
  return TabTarget{Profile(profile), Tab(tab)};
}

SavedTarget Saved(int space, std::string saved_id = "saved-1",
                  int profile = 1) {
  return SavedTarget{Profile(profile), Space(space),
                     SavedId(std::move(saved_id))};
}

// Opaque host-model split identity (DisplayedSplit::split_id is TabId-typed).
TabId SplitIdOf(int value) { return TabId("split-" + std::to_string(value)); }

// Expected-value helpers for ViewportRecord::displayed comparisons, wrapped
// in DisplayedPresentation.
DisplayedPresentation SpaceDisplay(int value) {
  return DisplayedTab{Tab(value), /*is_favorite=*/false};
}

DisplayedPresentation FavoriteDisplay(int value) {
  return DisplayedTab{Tab(value), /*is_favorite=*/true};
}

DisplayedTab RemoteDisplay(int value, bool favorite = false) {
  return DisplayedTab{Tab(value), favorite};
}

// A two-pane split display: panes in host visual order, both space-host tabs
// (splits are space-host-only).
DisplayedPresentation SplitDisplay(int split, int first, int second,
                                   int active_pane) {
  return DisplayedSplit{SplitIdOf(split),
                        {DisplayedTab{Tab(first), /*is_favorite=*/false},
                         DisplayedTab{Tab(second), /*is_favorite=*/false}},
                        active_pane};
}

class FakeProfileLoader final : public ProfileLoader {
public:
  bool Exists(const ProfileKey &profile_key) const override {
    return profile_exists && !missing_profiles.contains(profile_key);
  }

  struct Request {
    ProfileKey profile_key;
    Callback callback;
  };

  void Load(const ProfileKey &profile_key, Callback callback) override {
    requests.push_back(Request{profile_key, std::move(callback)});
  }

  void CompleteNext(bool success) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(success);
  }

  std::deque<Request> requests;
  bool profile_exists = true;
  std::set<ProfileKey> missing_profiles;
};

class FakePresentationBackend final : public PresentationBackend {
public:
  struct ReplaceCall {
    ViewportId viewport_id;
    std::optional<HostHandle> old_host;
    std::optional<HostHandle> target_host;
    ProfileKey profile_key;
    std::optional<TabId> target_tab;
    bool require_target = false;
    std::vector<TabId> excluded_tabs;
  };

  bool Detach(const ViewportId &viewport_id) override {
    detach_calls.push_back(viewport_id);
    if (fail_detach || !attached.contains(viewport_id)) {
      fail_detach = false;
      return false;
    }
    attached[viewport_id] = std::nullopt;
    displayed[viewport_id] = std::nullopt;
    return true;
  }

  void BeginModelMutationSuppression() override {
    ++suppression_begin_count;
    model_mutation_suppressed = true;
  }

  void EndModelMutationSuppression() override {
    ++suppression_end_count;
    model_mutation_suppressed = false;
  }

  PresentationReplaceResult
  Replace(const ViewportId &viewport_id, std::optional<HostHandle> old_host,
          std::optional<HostHandle> target_host, const ProfileKey &profile_key,
          std::optional<TabId> target_tab, bool require_target,
          const std::vector<TabId> &excluded_tabs) override {
    calls.push_back({viewport_id, old_host, target_host, profile_key,
                     target_tab, require_target, excluded_tabs});
    if (fail_on_call && calls.size() == *fail_on_call) {
      fail_on_call.reset();
      return {};
    }
    if (fail_next_without_restore) {
      fail_next_without_restore = false;
      PresentationReplaceResult failed;
      failed.previous_restored = false;
      return failed;
    }
    if (fail_next_calls > 0) {
      --fail_next_calls;
      return {};
    }
    if (fail_next) {
      fail_next = false;
      return {};
    }
    PresentationReplaceResult result;
    if (unexpected_display_next) {
      unexpected_display_next = false;
      result.success = true;
      result.displayed_tab = DisplayedTab{Tab(999), false};
      attached[viewport_id] = target_host;
      displayed[viewport_id] = result.displayed_tab;
      return result;
    }
    // Stand-ins for the committed space host's TabStripModel and the profile's
    // favorites host. Tab-id resolution spans both; only the space host
    // participates in active/nearest fallbacks (the favorites host's active tab
    // is a focus follower — never a resolution input).
    const std::vector<TabId> *tabs =
        target_host ? &host_tabs[*target_host] : nullptr;
    const std::vector<TabId> &favorites = favorites_tabs[profile_key];
    const auto excluded = [&](const TabId &tab) {
      return std::ranges::contains(excluded_tabs, tab);
    };
    const auto host_eligible = [&](const TabId &tab) {
      return tabs && std::ranges::contains(*tabs, tab) && !excluded(tab);
    };
    const auto resolve_target =
        [&](const TabId &tab) -> std::optional<DisplayedTab> {
      if (host_eligible(tab)) {
        return DisplayedTab{tab, /*is_favorite=*/false};
      }
      if (std::ranges::contains(favorites, tab) && !excluded(tab)) {
        return DisplayedTab{tab, /*is_favorite=*/true};
      }
      return std::nullopt;
    };
    if (require_target) {
      CHECK(target_tab.has_value());
      result.displayed_tab = resolve_target(*target_tab);
      if (!result.displayed_tab) {
        return {};
      }
    } else {
      // The documented resolution chain: preferred tab (either host),
      // space-host active, nearest-by-index to the space host's active
      // index, else Landing.
      if (target_tab) {
        result.displayed_tab = resolve_target(*target_tab);
      }
      if (!result.displayed_tab && tabs) {
        const std::optional<TabId> active = host_active[*target_host];
        if (active && host_eligible(*active)) {
          result.displayed_tab = DisplayedTab{*active, false};
        } else {
          size_t active_index = 0;
          for (size_t i = 0; i < tabs->size(); ++i) {
            if (active && (*tabs)[i] == *active) {
              active_index = i;
            }
          }
          std::optional<size_t> best;
          for (size_t i = 0; i < tabs->size(); ++i) {
            if (!host_eligible((*tabs)[i])) {
              continue;
            }
            const size_t distance =
                i > active_index ? i - active_index : active_index - i;
            const size_t best_distance =
                best ? (*best > active_index ? *best - active_index
                                             : active_index - *best)
                     : 0;
            if (!best || distance < best_distance) {
              best = i;
            }
          }
          if (best) {
            result.displayed_tab = DisplayedTab{(*tabs)[*best], false};
          }
        }
      }
    }
    // Split resolution mirrors production: only the committed space host can
    // own a split. A favourite is never a split member.
    if (result.displayed_tab && !result.displayed_tab->is_favorite) {
      for (const HostSplit &split : host_splits[*target_host]) {
        const TabId &resolved = result.displayed_tab->tab_id;
        const auto active = std::ranges::find(split.tabs, resolved);
        if (active == split.tabs.end()) {
          continue;
        }
        if (std::ranges::all_of(split.tabs, host_eligible)) {
          DisplayedSplit shown{split.split_id, {},
                               static_cast<int>(active - split.tabs.begin())};
          for (const auto &id : split.tabs) {
            shown.panes.push_back({id, false});
          }
          result.displayed_split = std::move(shown);
          result.displayed_tab.reset();
        }
        break;
      }
    }
    result.success = true;
    attached[viewport_id] = target_host;
    displayed[viewport_id] =
        result.displayed_split
            ? std::make_optional(
                  result.displayed_split
                      ->panes[result.displayed_split->active_pane])
            : result.displayed_tab;
    if (on_replace) {
      on_replace.Run();
    }
    return result;
  }

  PresentationReplaceResult
  CreateSplit(const ViewportId &viewport_id, HostHandle host,
              const ProfileKey &profile_key, const TabId &displayed_tab,
              const TabId &other_tab, std::optional<SplitSide> other_side,
              const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    std::vector<TabId> &tabs = host_tabs[host];
    if (!std::ranges::contains(tabs, displayed_tab) ||
        !std::ranges::contains(tabs, other_tab) ||
        host_active[host] != displayed_tab || !host_splits[host].empty()) {
      return {};
    }
    // The requested side orders the panes; unset keeps the stand-in's
    // displayed-first order.
    HostSplit split{SplitIdOf(++next_split),
                    other_side == SplitSide::kLeft
                        ? std::vector{other_tab, displayed_tab}
                        : std::vector{displayed_tab, other_tab}};
    host_splits[host].push_back(split);
    PresentationReplaceResult result =
        Replace(viewport_id, host, host, profile_key, displayed_tab,
                /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      host_splits[host].clear();
    }
    return result;
  }

  PresentationReplaceResult CreateSplitActivatingTarget(
      const ViewportId &viewport_id, HostHandle host,
      const ProfileKey &profile_key, const TabId &displayed_tab,
      const TabId &other_tab, std::optional<SplitSide> other_side,
      const std::vector<TabId> &excluded_tabs) override {
    // The backend asks what this window shows. Another window of the same
    // space may have made its own tab the active one.
    if (const auto &shown = displayed[viewport_id];
        shown && shown->tab_id == displayed_tab) {
      host_active[host] = displayed_tab;
    }
    PresentationReplaceResult result =
        CreateSplit(viewport_id, host, profile_key, displayed_tab, other_tab,
                    other_side, excluded_tabs);
    if (result.displayed_split) {
      const auto pane = std::ranges::find(result.displayed_split->panes,
                                          other_tab, &DisplayedTab::tab_id);
      result.displayed_split->active_pane =
          std::exchange(refusable_split_next, false)
              ? 7
              : static_cast<int>(pane - result.displayed_split->panes.begin());
      displayed[viewport_id] = *pane;
    }
    return result;
  }

  PresentationReplaceResult
  InsertSplitPane(const ViewportId &viewport_id, HostHandle host,
                  const ProfileKey &profile_key,
                  const DisplayedSplit &original, int at, const TabId &joining,
                  const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    HostSplit *split = FindHostSplit(host, original);
    if (!split || !std::ranges::contains(host_tabs[host], joining) ||
        std::exchange(fail_next, false)) {
      return {};
    }
    split->tabs.insert(split->tabs.begin() + at, joining);
    return Replace(viewport_id, host, host, profile_key, joining,
                   /*require_target=*/true, excluded_tabs);
  }

  bool HasRoomForAnotherPane(const ViewportId &, HostHandle,
                             const ProfileKey &,
                             const DisplayedPresentation &) override {
    return has_room;
  }

  bool IsTabLive(const ProfileKey &profile_key, const TabId &tab_id) override {
    return std::ranges::contains(favorites_tabs[profile_key], tab_id) ||
           std::ranges::any_of(host_tabs, [&](const auto &host) {
             return std::ranges::contains(host.second, tab_id);
           });
  }

  PresentationReplaceResult
  CloseSplit(const ViewportId &viewport_id, HostHandle host,
             const ProfileKey &profile_key,
             const DisplayedSplit &displayed_split,
             const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    auto &splits = host_splits[host];
    auto it = std::ranges::find(splits, displayed_split.split_id,
                                &HostSplit::split_id);
    if (it == splits.end()) {
      return {};
    }
    const HostSplit saved = *it;
    splits.erase(it);
    const TabId active =
        displayed_split.panes[displayed_split.active_pane].tab_id;
    PresentationReplaceResult result =
        Replace(viewport_id, host, host, profile_key, active,
                /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      splits.push_back(saved);
    }
    return result;
  }

  // The stand-in for a host model's split fact: which tabs are split together,
  // in visual order, and pane 0's share. The split FACT lives here (the "host
  // model"), never in WorkspaceState.
  struct HostSplit {
    TabId split_id;
    std::vector<TabId> tabs;
    double ratio = 0.5;
    SplitLayout layout = SplitLayout::kSideBySide;
  };

  HostSplit *FindHostSplit(HostHandle host, const DisplayedSplit &split) {
    for (HostSplit &candidate : host_splits[host]) {
      if (candidate.split_id == split.split_id &&
          std::ranges::equal(candidate.tabs, split.panes, {},
                             std::identity{}, &DisplayedTab::tab_id)) {
        return &candidate;
      }
    }
    return nullptr;
  }

  bool SetSplitRatio(const ViewportId &viewport_id, HostHandle host,
                     const ProfileKey &profile_key,
                     const DisplayedSplit &displayed_split,
                     double ratio) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    HostSplit *split = FindHostSplit(host, displayed_split);
    if (!split || std::exchange(fail_next, false)) {
      return false;
    }
    split->ratio = ratio;
    return true;
  }

  PresentationReplaceResult
  SwapSplit(const ViewportId &viewport_id, HostHandle host,
            const ProfileKey &profile_key,
            const DisplayedSplit &displayed_split,
            const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    ++swap_calls;
    HostSplit *split = FindHostSplit(host, displayed_split);
    if (!split || std::exchange(fail_next, false)) {
      return {};
    }
    const HostSplit saved = *split;
    std::swap(split->tabs[0], split->tabs[1]);
    split->ratio = 1.0 - split->ratio;
    PresentationReplaceResult result = Replace(
        viewport_id, host, host, profile_key,
        displayed_split.panes[displayed_split.active_pane].tab_id,
        /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      *FindHostSplitById(host, saved.split_id) = saved;
    }
    return result;
  }

  PresentationReplaceResult
  OpenUrlInSplit(const ViewportId &viewport_id, HostHandle host,
                 const ProfileKey &profile_key, const TabId &anchor_tab,
                 const std::string &url, SplitSide side, bool opened_active,
                 const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    opened_urls.push_back(url);
    std::vector<TabId> &tabs = host_tabs[host];
    const auto anchor = std::ranges::find(tabs, anchor_tab);
    if (anchor == tabs.end() || host_active[host] != anchor_tab ||
        !host_splits[host].empty() || std::exchange(fail_next, false)) {
      return {};
    }
    const TabId opened = Tab(++next_opened_tab);
    tabs.insert(side == SplitSide::kLeft ? anchor : anchor + 1, opened);
    host_splits[host].push_back(
        HostSplit{SplitIdOf(++next_split),
                  side == SplitSide::kLeft ? std::vector{opened, anchor_tab}
                                           : std::vector{anchor_tab, opened}});
    PresentationReplaceResult result =
        Replace(viewport_id, host, host, profile_key,
                opened_active ? opened : anchor_tab,
                /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      host_splits[host].clear();
      std::erase(tabs, opened);
    }
    return result;
  }

  bool UndoOpenUrlInSplit(const ViewportId &viewport_id, HostHandle host,
                          const ProfileKey &profile_key,
                          const DisplayedSplit &created,
                          const TabId &anchor_tab,
                          const std::vector<TabId> &excluded_tabs) override {
    ++undo_open_calls;
    if (!FindHostSplit(host, created)) {
      return false;
    }
    host_splits[host].clear();
    for (const DisplayedTab &pane : created.panes) {
      if (pane.tab_id != anchor_tab) {
        std::erase(host_tabs[host], pane.tab_id);
      }
    }
    const PresentationReplaceResult single =
        Replace(viewport_id, host, host, profile_key, anchor_tab,
                /*require_target=*/true, excluded_tabs);
    return single.success && single.displayed_tab &&
           single.displayed_tab->tab_id == anchor_tab;
  }

  bool SetSplitLayout(const ViewportId &viewport_id, HostHandle host,
                      const ProfileKey &profile_key,
                      const DisplayedSplit &displayed_split,
                      SplitLayout layout) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    HostSplit *split = FindHostSplit(host, displayed_split);
    if (!split || std::exchange(fail_next, false)) {
      return false;
    }
    split->layout = layout;
    return true;
  }

  // UpdateTabInSplit(kSwap) stand-in: the replacement takes the pane and
  // the replaced tab takes the replacement's old index, staying open.
  PresentationReplaceResult
  ReplaceSplitPane(const ViewportId &viewport_id, HostHandle host,
                   const ProfileKey &profile_key,
                   const DisplayedSplit &displayed_split, int pane,
                   const TabId &replacement, int active_pane,
                   const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    ++replace_pane_calls;
    HostSplit *split = FindHostSplit(host, displayed_split);
    std::vector<TabId> &tabs = host_tabs[host];
    const auto replacement_it = std::ranges::find(tabs, replacement);
    const auto replaced_it =
        split ? std::ranges::find(tabs, split->tabs[pane]) : tabs.end();
    const bool replacement_in_split = std::ranges::any_of(
        host_splits[host], [&](const HostSplit &candidate) {
          return std::ranges::contains(candidate.tabs, replacement);
        });
    if (!split || replacement_it == tabs.end() || replaced_it == tabs.end() ||
        replacement_in_split || std::exchange(fail_next, false)) {
      return {};
    }
    const HostSplit saved = *split;
    std::iter_swap(replacement_it, replaced_it);
    split->tabs[pane] = replacement;
    const TabId active = split->tabs[active_pane];
    PresentationReplaceResult result =
        Replace(viewport_id, host, host, profile_key, active,
                /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      std::iter_swap(std::ranges::find(tabs, replacement),
                     std::ranges::find(tabs, saved.tabs[pane]));
      *FindHostSplitById(host, saved.split_id) = saved;
    }
    return result;
  }

  PresentationReplaceResult
  OpenUrlReplacingPane(const ViewportId &viewport_id, HostHandle host,
                       const ProfileKey &profile_key,
                       const DisplayedSplit &displayed_split, int pane,
                       const std::string &url,
                       const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    opened_urls.push_back(url);
    HostSplit *split = FindHostSplit(host, displayed_split);
    if (!split || std::exchange(fail_next, false)) {
      return {};
    }
    std::vector<TabId> &tabs = host_tabs[host];
    const TabId opened = Tab(++next_opened_tab);
    const HostSplit saved = *split;
    tabs.insert(std::ranges::find(tabs, split->tabs[pane]), opened);
    split->tabs[pane] = opened;
    PresentationReplaceResult result = Replace(
        viewport_id, host, host, profile_key, saved.tabs[1 - pane],
        /*require_target=*/true, excluded_tabs);
    if (!result.success) {
      *FindHostSplitById(host, saved.split_id) = saved;
      std::erase(tabs, opened);
      return result;
    }
    result.opened_tabs = {opened};
    return result;
  }

  PresentationReplaceResult
  PresentSavedSplit(const ViewportId &viewport_id, HostHandle host,
                    const ProfileKey &profile_key,
                    const SavedSplitPresentation &saved,
                    const std::vector<TabId> &excluded_tabs) override {
    split_mutations_were_suppressed &= model_mutation_suppressed;
    ++present_saved_calls;
    std::vector<TabId> &tabs = host_tabs[host];
    std::vector<TabId> opened;
    const auto unwind = [&](std::optional<TabId> formed) {
      if (formed) {
        std::erase_if(host_splits[host], [&](const HostSplit &split) {
          return split.split_id == *formed;
        });
      }
      for (const TabId &tab : opened) {
        std::erase(tabs, tab);
      }
      return PresentationReplaceResult{};
    };
    for (const SavedSplitPresentation::Pane &pane : saved.panes) {
      if (std::ranges::contains(tabs, pane.tab_id)) {
        continue;
      }
      if (fail_materialize && *fail_materialize == pane.tab_id) {
        fail_materialize.reset();
        return unwind(std::nullopt);
      }
      tabs.push_back(pane.tab_id);
      opened.push_back(pane.tab_id);
    }
    std::vector<TabId> ids;
    for (const auto &pane : saved.panes) {
      ids.push_back(pane.tab_id);
    }
    std::optional<TabId> formed;
    const auto existing =
        std::ranges::find(host_splits[host], ids, &HostSplit::tabs);
    if (existing == host_splits[host].end()) {
      for (const HostSplit &split : host_splits[host]) {
        if (std::ranges::any_of(ids, [&](const TabId &id) {
              return std::ranges::contains(split.tabs, id);
            })) {
          return unwind(std::nullopt);
        }
      }
      formed = SplitIdOf(++next_split);
      host_splits[host].push_back(
          HostSplit{*formed, ids, saved.ratio, saved.layout});
    }
    PresentationReplaceResult result = Replace(
        viewport_id, host, host, profile_key, ids[saved.active_pane],
        /*require_target=*/true, excluded_tabs);
    if (!result.success || !result.displayed_split) {
      return unwind(formed);
    }
    result.opened_tabs = opened;
    result.formed_split = formed.has_value();
    return result;
  }

  bool UnwindSplitEffect(HostHandle host, const ProfileKey &profile_key,
                         const DisplayedSplit &split,
                         const std::vector<TabId> &opened_tabs,
                         bool formed_split) override {
    ++unwind_calls;
    if (std::exchange(fail_unwind, false)) {
      return false;
    }
    if (formed_split) {
      std::erase_if(host_splits[host], [&](const HostSplit &candidate) {
        return candidate.split_id == split.split_id;
      });
    }
    for (const TabId &tab : opened_tabs) {
      std::erase(host_tabs[host], tab);
    }
    return true;
  }

  void Focus(const ViewportId &viewport_id) override {
    focused.push_back(viewport_id);
  }

  HostSplit *FindHostSplitById(HostHandle host, const TabId &split_id) {
    auto it =
        std::ranges::find(host_splits[host], split_id, &HostSplit::split_id);
    return it == host_splits[host].end() ? nullptr : &*it;
  }

  std::vector<ReplaceCall> calls;
  std::vector<ViewportId> detach_calls;
  std::map<ViewportId, std::optional<HostHandle>> attached;
  std::map<ViewportId, std::optional<DisplayedTab>> displayed;
  // The stand-in for each host's authoritative TabStripModel.
  std::map<HostHandle, std::vector<TabId>> host_tabs;
  std::map<HostHandle, std::optional<TabId>> host_active;
  std::map<HostHandle, std::vector<HostSplit>> host_splits;
  bool model_mutation_suppressed = false;
  bool split_mutations_were_suppressed = true;
  int suppression_begin_count = 0;
  int suppression_end_count = 0;
  // The stand-in for each profile's favorites-host model. Deliberately no
  // active-tab entry: the favorites host's active tab is a follower recorded on
  // the host backend (ActivateFavorite) and is never read back during
  // resolution.
  std::map<ProfileKey, std::vector<TabId>> favorites_tabs;
  std::vector<ViewportId> focused;
  base::RepeatingClosure on_replace;
  bool fail_next = false;
  bool has_room = true;
  // The next activating split reports a pane it doesn't have, so the
  // authority refuses it after the effect.
  bool refusable_split_next = false;
  bool unexpected_display_next = false;
  int fail_next_calls = 0;
  std::optional<size_t> fail_on_call;
  bool fail_next_without_restore = false;
  bool fail_detach = false;
  int next_split = 100;
  int next_opened_tab = 500;
  int swap_calls = 0;
  int undo_open_calls = 0;
  int replace_pane_calls = 0;
  int present_saved_calls = 0;
  int unwind_calls = 0;
  bool fail_unwind = false;
  std::optional<TabId> fail_materialize;
  std::vector<std::string> opened_urls;
};

class FakeHostBackend final : public SpaceHostBackend {
public:
  struct Request {
    SpaceId space_id;
    ProfileKey profile_key;
    Callback callback;
  };

  void PrepareSpace(const SpaceId &space_id, const ProfileKey &profile_key,
                    Callback callback) override {
    requests.push_back(Request{space_id, profile_key, std::move(callback)});
  }

  void OnProfileRestoreComplete(const ProfileKey &profile_key,
                                bool success) override {}
  void OnProfileRestoreAbandoned(const ProfileKey &profile_key) override {}

  void RetireHost(HostHandle host) override { retired.push_back(host); }

  // Models the production carry: the candidate must be empty, and both orders
  // are read back from the modeled host models after the copy.
  std::optional<RebindTabCarryReceipt>
  CarryTabsForRebind(HostHandle source_host, HostHandle target_host) override {
    carries.push_back({source_host, target_host});
    if (!carry_success || !presentation ||
        !presentation->host_tabs[target_host].empty()) {
      return std::nullopt;
    }
    RebindTabCarryReceipt receipt{source_host, target_host};
    receipt.source_tabs = presentation->host_tabs[source_host];
    std::vector<TabId> copied = receipt.source_tabs;
    if (drop_carried_tab && !copied.empty()) {
      copied.pop_back();
    }
    presentation->host_tabs[target_host] = copied;
    receipt.carried_tabs = presentation->host_tabs[target_host];
    for (const FakePresentationBackend::HostSplit &split :
         presentation->host_splits[source_host]) {
      receipt.source_splits.push_back(split.tabs);
      presentation->host_splits[target_host].push_back(split);
      receipt.carried_splits.push_back(split.tabs);
    }
    return receipt;
  }

  void ActivateTab(HostHandle host, const TabId &tab_id) override {
    activated.push_back({host, tab_id});
    // Model reality: host activation follows the coordinator's instruction,
    // so subsequent resolutions observe the moved active tab.
    if (presentation) {
      presentation->host_active[host] = tab_id;
    }
  }

  void ActivateFavorite(const ViewportId &viewport_id,
                        const TabId &tab_id) override {
    // Favorites-host active-follows-focus. Recorded only: the favorites host's
    // active tab is a follower — resolution never reads it, so the fake keeps
    // no active entry for it.
    favorite_activated.push_back({viewport_id, tab_id});
  }

  void CompleteNext(std::optional<PreparedHost> host, bool success = true) {
    ASSERT_FALSE(requests.empty());
    Callback callback = std::move(requests.front().callback);
    requests.pop_front();
    std::move(callback).Run(HostPreparationResult{success, std::move(host)});
  }

  PreparedHost MatchingHost(HostHandle handle) const {
    CHECK(!requests.empty());
    return PreparedHost{requests.front().space_id, requests.front().profile_key,
                        handle};
  }

  std::deque<Request> requests;
  std::vector<HostHandle> retired;
  std::vector<std::pair<HostHandle, HostHandle>> carries;
  bool carry_success = true;
  bool drop_carried_tab = false;
  std::vector<std::pair<HostHandle, TabId>> activated;
  std::vector<std::pair<ViewportId, TabId>> favorite_activated;
  raw_ptr<FakePresentationBackend> presentation = nullptr;
};

class FakeFavoriteBackend final : public FavoriteBackend {
public:
  FavoriteRowResolution ResolveRowAndLiveInstance(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const std::string &saved_id, const TabId &tab_id) override {
    calls.push_back("resolve");
    if (!resolve_success || saved_id != row_saved_id || tab_id != row_tab_id) {
      return {};
    }
    return {true, row_favorite, live,
            live ? std::make_optional(live_favorite) : std::nullopt};
  }

  FavoriteTargetPreparation PrepareTargetHost(const SpaceId &space_id,
                                              const ProfileKey &profile_key,
                                              bool favorite) override {
    calls.push_back(favorite ? "prepare_favorites" : "prepare_space");
    const auto host = prepared_hosts.find(space_id);
    return {prepare_success,
            !favorite && prepare_success
                ? std::make_optional(PreparedHost{
                      space_id, profile_key,
                      host != prepared_hosts.end() ? host->second
                                                   : HostHandle(1)})
                : std::nullopt};
  }

  FavoriteLiveResolution
  ResolveFavoriteLiveInstance(const ProfileKey &profile_key,
                              const TabId &tab_id) override {
    calls.push_back("resolve_external_favorite");
    if (!resolve_success || tab_id != row_tab_id) {
      return {};
    }
    return {true, live, live && live_favorite};
  }

  bool BeginProjectionSuppression(const ProfileKey &profile_key) override {
    calls.push_back("begin_suppression");
    if (!suppression_success) {
      return false;
    }
    suppressed = true;
    return true;
  }

  void EndProjectionSuppression(const ProfileKey &profile_key) override {
    calls.push_back("end_suppression");
    suppressed = false;
  }

  std::optional<FavoriteLiveMoveReceipt>
  MoveLiveInstance(const SpaceId &space_id, const ProfileKey &profile_key,
                   const TabId &tab_id, bool favorite, bool activate_target,
                   std::optional<HostHandle> prepared_space_host) override {
    calls.push_back(favorite ? "move_live_to_favorites" : "move_live_to_space");
    last_move_activated = activate_target;
    last_live_move_space = space_id;
    if (!live_move_success || (activate_target && !activation_success)) {
      return std::nullopt;
    }
    FavoriteLiveMoveReceipt receipt{
        space_id, profile_key, tab_id, favorite, std::nullopt,
        HostTabMoveReceipt{profile_key, tab_id, -1, -1, live_index,
                           target_index, source_selection, target_selection}};
    live_favorite = favorite;
    live_index = target_index;
    source_selection = {};
    target_selection = {{target_index}, target_index, target_index};
    last_receipt = receipt;
    return receipt;
  }

  bool UndoLiveInstanceMove(const FavoriteLiveMoveReceipt &receipt) override {
    calls.push_back("undo_live_move");
    last_receipt = receipt;
    if (!undo_success) {
      return false;
    }
    live_favorite = !receipt.moved_to_favorite;
    live_index = receipt.host_move.source_index;
    source_selection = receipt.host_move.source_selection;
    target_selection = receipt.host_move.target_selection;
    return true;
  }

  bool RecoverLiveInstanceToDurableState(
      const SpaceId &space_id, const ProfileKey &profile_key,
      const TabId &tab_id, bool durable_favorite,
      std::optional<HostHandle> prepared_space_host) override {
    calls.push_back("recover_live_to_durable");
    if (!recovery_success) {
      return false;
    }
    live_favorite = durable_favorite;
    return true;
  }

  bool MoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                       const std::string &saved_id, bool favorite,
                       std::optional<SavedRowPlacement> placement) override {
    calls.push_back(favorite ? "move_row_to_favorites" : "move_row_to_space");
    last_row_space = space_id;
    if (!durable_success) {
      return false;
    }
    row_favorite = favorite;
    last_target_placement = std::move(placement);
    return true;
  }

  bool RemoveBookmarkRow(const SpaceId &space_id, const ProfileKey &profile_key,
                         const std::string &saved_id) override {
    calls.push_back("remove_row");
    if (!durable_success) {
      return false;
    }
    row_removed = true;
    return true;
  }

  void SyncSavedTabs(const ProfileKey &profile_key) override {
    calls.push_back("sync_saved");
    ++sync_count;
  }

  SavedSpaceLiveResolution ResolveSavedSpaceLiveInstance(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id) override {
    calls.push_back("resolve_saved_space_live");
    if (!saved_space_resolution_success || tab_id != row_tab_id ||
        !saved_live_space) {
      return {};
    }
    return {true, true, *saved_live_space == target_space_id};
  }

  std::optional<SavedSpaceLiveMoveReceipt> MoveSavedLiveInstanceBetweenSpaces(
      const SpaceId &source_space_id, const SpaceId &target_space_id,
      const ProfileKey &profile_key, const TabId &tab_id,
      std::optional<size_t>) override {
    calls.push_back("move_saved_space_live");
    if (!saved_space_move_success || !saved_live_space ||
        *saved_live_space != source_space_id || tab_id != row_tab_id) {
      return std::nullopt;
    }
    SavedSpaceLiveMoveReceipt receipt{source_space_id, target_space_id,
                                      profile_key, tab_id};
    saved_live_space = target_space_id;
    return receipt;
  }

  bool CanRemoveSpaceFolder(const SpaceId &space_id,
                            const ProfileKey &profile_key) override {
    calls.push_back("can_remove_space_folder");
    return space_folder_removal_success;
  }

  bool RemoveSpaceFolder(const SpaceId &space_id,
                         const ProfileKey &profile_key) override {
    calls.push_back("remove_space_folder");
    removed_space_folders.push_back(space_id);
    if (space_folder_removal_success) {
      space_folders.erase({profile_key, space_id});
    }
    return space_folder_removal_success;
  }

  bool CanMoveSpaceFolder(const SpaceId &space_id,
                          const ProfileKey &source_profile_key,
                          const ProfileKey &target_profile_key) override {
    calls.push_back("can_move_space_folder");
    return space_folder_move_success;
  }

  // Models one profile's BookmarkModel per key: `space_folders[{profile,
  // space}]` is the folder's node count.
  std::optional<SpaceFolderCopyReceipt>
  CopySpaceFolderToProfile(const SpaceId &space_id,
                           const ProfileKey &source_profile_key,
                           const ProfileKey &target_profile_key) override {
    calls.push_back("copy_space_folder");
    if (!space_folder_copy_success) {
      return std::nullopt;
    }
    const auto source = space_folders.find({source_profile_key, space_id});
    const size_t source_nodes =
        source == space_folders.end() ? 0 : source->second;
    const size_t copied_nodes =
        source_nodes > 0 && truncate_folder_copy ? source_nodes - 1
                                                 : source_nodes;
    if (copied_nodes > 0) {
      space_folders[{target_profile_key, space_id}] = copied_nodes;
    }
    return SpaceFolderCopyReceipt{space_id, source_profile_key,
                                  target_profile_key, source_nodes,
                                  copied_nodes};
  }

  int disturbed = 0, saves = 0;
  bool save_copy = true;
  void SaveSpaceFolderCopy(const SpaceId&, const std::optional<ProfileKey>&,
                           const ProfileKey&,
                           base::OnceCallback<void(bool, bool)> done) override {
    std::move(done).Run(save_copy, ++saves > disturbed);
  }
  bool UndoSpaceFolderCopy(const SpaceFolderCopyReceipt &receipt) override {
    calls.push_back("undo_space_folder_copy");
    space_folders.erase({receipt.target_profile_key, receipt.space_id});
    return true;
  }

  void ResetCalls() { calls.clear(); }

  std::string row_saved_id = "saved-1";
  TabId row_tab_id = Tab(1);
  bool row_favorite = false;
  bool live = true;
  bool live_favorite = false;
  bool row_removed = false;
  std::optional<SavedRowPlacement> last_target_placement;
  bool resolve_success = true;
  bool prepare_success = true;
  bool suppression_success = true;
  bool live_move_success = true;
  bool activation_success = true;
  bool last_move_activated = false;
  bool durable_success = true;
  bool undo_success = true;
  bool recovery_success = true;
  bool suppressed = false;
  size_t live_index = 3;
  size_t target_index = 5;
  FavoriteHostSelectionReceipt source_selection{{1, 3}, 3, 1};
  FavoriteHostSelectionReceipt target_selection{{0, 2}, 2, 0};
  std::optional<FavoriteLiveMoveReceipt> last_receipt;
  std::optional<SpaceId> saved_live_space;
  bool saved_space_resolution_success = true;
  bool saved_space_move_success = true;
  int sync_count = 0;
  std::vector<std::string> calls;
  std::map<SpaceId, HostHandle> prepared_hosts;
  std::optional<SpaceId> last_live_move_space;
  std::optional<SpaceId> last_row_space;
  std::vector<SpaceId> removed_space_folders;
  bool space_folder_removal_success = true;
  std::map<std::pair<ProfileKey, SpaceId>, size_t> space_folders;
  bool space_folder_move_success = true;
  bool space_folder_copy_success = true;
  bool truncate_folder_copy = false;
};

class FakeProjectionSink final : public WorkspaceProjectionSink {
public:
  CatalogPersistOutcome PersistCatalogMutation(const WorkspaceSnapshot& snapshot,
                                               const CatalogEdit&) override {
    persistence_candidates.push_back(snapshot);
    const bool committed =
        persist_hook ? persist_hook.Run(snapshot) : persistence_success;
    if (committed) {
      return CatalogPersistOutcome::kCommitted;
    }
    // Existing tests describe a refusal as `persistence_success = false`;
    // this names WHICH refusal so the create path's reporting can be tested.
    return persistence_refusal;
  }

  void Publish(const WorkspaceSnapshot &snapshot) override {
    snapshots.push_back(snapshot);
    if (check_published) {
      check_published.Run();
    }
    if (on_publish) {
      on_publish.Run();
    }
  }

  std::vector<WorkspaceSnapshot> snapshots;
  std::vector<WorkspaceSnapshot> persistence_candidates;
  bool persistence_success = true;
  CatalogPersistOutcome persistence_refusal =
      CatalogPersistOutcome::kWriteFailed;
  base::RepeatingCallback<bool(const WorkspaceSnapshot &)> persist_hook;
  base::RepeatingClosure on_publish;
  // Set by the fixture: the authority's invariants at every publication.
  base::RepeatingClosure check_published;
};

class FakePeekBackend final : public PeekBackend {
public:
  bool ValidateAnchor(const PeekOpenIntent &intent) override {
    ++validate_calls;
    return validate_success && intent.anchor_saved_id == SavedId("saved-peek");
  }

  std::optional<PeekCreationReceipt> Create(const PeekOpenIntent &intent,
                                            uint64_t generation) override {
    ++create_calls;
    if (!create_success) {
      return std::nullopt;
    }
    last_creation = PeekCreationReceipt{
        ProfileScopedAnchor{intent.profile_key, intent.anchor_tab_id},
        generation, intent.anchor_saved_id,
        TabId("peek-" + std::to_string(generation)),
        PeekHostHandle(generation + 100)};
    return last_creation;
  }

  bool BeginNavigation(const PeekCreationReceipt &receipt,
                       const GURL &destination) override {
    ++navigation_calls;
    last_destination = destination;
    return navigation_success;
  }

  bool ValidateOpening(const PeekRecord &) override {
    return opening_validation_success;
  }

  void Retire(const PeekCreationReceipt &receipt) override {
    retired.push_back(receipt.target());
  }

  bool Retire(const PeekRecord &record) override {
    retired.push_back(PeekTarget{record.anchor.profile_key,
                                 record.anchor.anchor_tab_id, record.generation,
                                 record.peek_tab_id});
    return retire_success;
  }

  bool Navigate(const PeekNavigationRequest &request) override {
    ++navigate_existing_calls;
    last_navigation_request = request;
    return navigate_existing_success;
  }

  std::optional<std::vector<PeekPlacementEffectReceipt>>
  ApplyPlacements(const std::vector<PeekPlacementEffect> &effects) override {
    ++placement_calls;
    if (!placement_success) {
      return std::nullopt;
    }
    // Production's ValidateOldPlacement: an old placement names a presenter
    // that is attached now, with this target.
    if (require_attached_old_placement &&
        std::ranges::any_of(effects, [&](const PeekPlacementEffect &effect) {
          const auto attached = placements.find(ProfileScopedAnchor{
              effect.target.profile_key, effect.target.anchor_tab_id});
          return effect.old_placement &&
                 (attached == placements.end() ||
                  attached->second != effect.old_placement);
        })) {
      return std::nullopt;
    }
    std::vector<PeekPlacementEffectReceipt> receipts;
    for (const PeekPlacementEffect &effect : effects) {
      PeekPlacementEffectReceipt receipt;
      receipt.effect = effect;
      receipt.old_verified = true;
      receipt.new_verified = true;
      receipts.push_back(std::move(receipt));
      placements[ProfileScopedAnchor{effect.target.profile_key,
                                     effect.target.anchor_tab_id}] =
          effect.new_placement;
    }
    return receipts;
  }

  bool RestorePlacements(
      const std::vector<PeekPlacementEffectReceipt> &receipts) override {
    ++restore_placement_calls;
    for (const PeekPlacementEffectReceipt &receipt : receipts) {
      placements[ProfileScopedAnchor{receipt.effect.target.profile_key,
                                     receipt.effect.target.anchor_tab_id}] =
          receipt.effect.old_placement;
    }
    return restore_success;
  }

  std::optional<PeekPromotionReceipt>
  Promote(const PeekPromotionRequest &request,
          const PeekRecord &record) override {
    ++promote_calls;
    PeekPromotionReceipt receipt;
    receipt.target = request.target.resource_target();
    receipt.source_viewport_id = request.target.source_viewport_id;
    receipt.destination_space_id = request.destination_space_id;
    receipt.profile_key = request.target.profile_key;
    receipt.source_host = record.peek_host_incarnation;
    receipt.destination_host = request.destination_host;
    receipt.destination_host_was_prepared =
        request.destination_host_was_prepared;
    receipt.host_move = HostTabMoveReceipt{request.target.profile_key,
                                           receipt.target.peek_tab_id};
    receipt.prior_presentation = request.prior_presentation;
    receipt.overlays_parked_verified = true;
    receipt.movement_verified = true;
    receipt.native_verified = promotion_native_verified;
    // The native effect the receipt claims: the Peek's contents joins the
    // destination host's strip and is attached to the source viewport.
    if (presentation) {
      presentation->host_tabs[request.destination_host].push_back(
          receipt.target.peek_tab_id);
      presentation->host_active[request.destination_host] =
          receipt.target.peek_tab_id;
      pre_promotion_native = presentation->displayed[receipt.source_viewport_id];
      presentation->displayed[receipt.source_viewport_id] =
          DisplayedTab{receipt.target.peek_tab_id, false};
      presentation->attached[receipt.source_viewport_id] =
          request.destination_host;
    }
    return receipt;
  }

  bool UndoPromotion(const PeekPromotionReceipt &receipt) override {
    ++undo_promotion_calls;
    if (undo_promotion_success && presentation) {
      std::erase(presentation->host_tabs[receipt.destination_host],
                 receipt.target.peek_tab_id);
      presentation->displayed[receipt.source_viewport_id] =
          pre_promotion_native;
    }
    return undo_promotion_success;
  }

  void RetirePromotedHost(const PeekPromotionReceipt &) override {
    ++retire_promoted_host_calls;
  }

  bool validate_success = true;
  bool create_success = true;
  bool navigation_success = true;
  bool opening_validation_success = true;
  bool placement_success = true;
  bool restore_success = true;
  bool retire_success = true;
  bool promotion_native_verified = true;
  bool undo_promotion_success = true;
  std::optional<TabId> OpenTabInSpaceHost(
      const HostHandle &host, const ProfileKey &profile_key,
      const GURL &destination, bool foreground) override {
    opened_in_space_host.push_back(host);
    const TabId tab = Tab(presentation->next_opened_tab++);
    presentation->host_tabs[host].push_back(tab);
    if (foreground) {
      presentation->host_active[host] = tab;
    }
    return tab;
  }

  GURL PeekRecoveryURL(const PeekRecord &) override { return recovery_url; }

  bool navigate_existing_success = true;
  bool require_attached_old_placement = false;
  GURL recovery_url;
  std::vector<HostHandle> opened_in_space_host;
  int validate_calls = 0;
  int create_calls = 0;
  int navigation_calls = 0;
  int placement_calls = 0;
  int restore_placement_calls = 0;
  int promote_calls = 0;
  int undo_promotion_calls = 0;
  int retire_promoted_host_calls = 0;
  int navigate_existing_calls = 0;
  GURL last_destination;
  std::optional<PeekCreationReceipt> last_creation;
  std::optional<PeekNavigationRequest> last_navigation_request;
  std::vector<PeekTarget> retired;
  std::map<ProfileScopedAnchor, std::optional<PeekPlacement>> placements;
  raw_ptr<FakePresentationBackend> presentation = nullptr;
  std::optional<DisplayedTab> pre_promotion_native;
};

class WorkspaceCoordinatorTest : public testing::Test {
protected:
  WorkspaceCoordinatorTest()
      : coordinator(profile_loader, hosts, favorites, presentation, peek,
                    projections) {
    hosts.presentation = &presentation;
    peek.presentation = &presentation;
    projections.check_published = base::BindRepeating(
        [](const WorkspaceCoordinator *coordinator) {
          std::string error;
          EXPECT_TRUE(coordinator->state().CheckInvariants(&error))
              << "published an invalid revision: " << error;
        },
        base::Unretained(&coordinator));
  }

  void Add(const SpaceId &space, const ProfileKey &profile) {
    std::optional<Status> result;
    coordinator.AddSpaceForTesting(space, profile,
                         base::BindOnce([](std::optional<Status> *out,
                                           Status status) { *out = status; },
                                        &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void AddViewport(const ViewportId &viewport) {
    std::optional<Status> result;
    coordinator.RegisterViewport(
        viewport, base::BindOnce([](std::optional<Status> *out,
                                    Status status) { *out = status; },
                                 &result));
    ASSERT_EQ(result, Status::kOk);
  }

  void CompleteSelectionWithHost(HostHandle handle) {
    profile_loader.CompleteNext(true);
    PreparedHost host = hosts.MatchingHost(handle);
    hosts.CompleteNext(host);
  }

  // Split View fixture state: viewport 1 shows Tab 1 of space 1, whose host
  // holds Tabs 1..3.
  void ShowFirstOfThreeTabs() {
    Add(Space(1), Profile(1));
    AddViewport(Viewport(1));
    presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
    presentation.host_active[HostHandle(1)] = Tab(1);
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(1));
  }

  // Runs one transaction and returns its outcome.
  template <typename Run>
  std::optional<TabSelectionOutcome> SplitOutcome(Run run) {
    std::optional<TabSelectionOutcome> outcome;
    run(base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                          TabSelectionOutcome value) { *out = value; },
                       &outcome));
    return outcome;
  }

  std::optional<DisplayedPresentation> DisplayedIn(const ViewportId &viewport) {
    return coordinator.state().FindViewport(viewport)->displayed;
  }

  DisplayedSplit FormSplitWith(int tab) {
    coordinator.CreateSplit(Viewport(1), Target(tab));
    return std::get<DisplayedSplit>(*DisplayedIn(Viewport(1)));
  }

  // A rebind loads the old profile (its saved folder moves out of that
  // BookmarkModel), then the target profile.
  void CompleteRebindProfileLoads(bool target_success) {
    profile_loader.CompleteNext(true);
    profile_loader.CompleteNext(target_success);
  }

  // State self-consistency is not enough evidence: the fakes are the native
  // side, so the oracle also checks that native and logical agree. Every
  // viewport's native attachment shows exactly the state's active tab; a
  // space-host tab is in that host's modeled strip; the focused viewport's
  // space-host tab is that host's active tab. Quarantined (unverified)
  // viewports are exempt from the native comparison only.
  void ExpectValid() {
    std::string error;
    EXPECT_TRUE(coordinator.state().CheckInvariants(&error)) << error;
    for (const ViewportRecord &viewport :
         coordinator.state().Snapshot().viewports) {
      const DisplayedTab *active = viewport.active_displayed_tab();
      // A quarantined viewport (a failed detach) records that its native
      // side is unknown; it is held to agreement once recovery verifies it.
      const bool verified = viewport.native_presentation_verification ==
                            NativePresentationVerification::kVerified;
      const auto native = presentation.displayed.find(viewport.id);
      if (verified && native != presentation.displayed.end()) {
        EXPECT_EQ(native->second ? std::make_optional(native->second->tab_id)
                                 : std::nullopt,
                  active ? std::make_optional(active->tab_id) : std::nullopt)
            << "native/logical divergence in " << viewport.id.value();
      }
      const SpaceRecord *space =
          coordinator.state().CommittedSpace(viewport.id);
      if (!active || active->is_favorite || !space || !space->host) {
        continue;
      }
      const auto modeled = presentation.host_tabs.find(*space->host);
      if (modeled == presentation.host_tabs.end() || modeled->second.empty()) {
        continue;
      }
      for (const DisplayedTab *tab : viewport.all_displayed_tabs()) {
        EXPECT_TRUE(std::ranges::contains(modeled->second, tab->tab_id))
            << tab->tab_id.value() << " displayed by " << viewport.id.value()
            << " is not in its space host";
      }
      if (viewport.focused) {
        EXPECT_EQ(presentation.host_active[*space->host], active->tab_id)
            << "focused " << viewport.id.value()
            << " shows a tab its host does not have active";
      }
    }
  }

  // "Active in another window" is derived, not stored: the viewport is at
  // Landing and its remembered tab is displayed by some other viewport.
  void ExpectRemoteActive(const ViewportId &viewport, const DisplayedTab &tab) {
    EXPECT_FALSE(coordinator.state().FindViewport(viewport)->displayed);
    const DisplayedTab *remote = coordinator.state().RemoteActiveTab(viewport);
    ASSERT_NE(remote, nullptr);
    EXPECT_EQ(*remote, tab);
  }

  FakeProfileLoader profile_loader;
  FakeHostBackend hosts;
  FakeFavoriteBackend favorites;
  FakePresentationBackend presentation;
  FakePeekBackend peek;
  FakeProjectionSink projections;
  WorkspaceCoordinator coordinator;
};

SpaceSeed CreateSeed(int space, int profile = 1) {
  return SpaceSeed{Space(space),
                   Profile(profile),
                   "Exact name",
                   "phosphor:briefcase",
                   {"#112233", "#445566"},
                   0.25,
                   1,
                   0.4};
}

PeekOpenIntent EligiblePeekIntent(int anchor = 7) {
  PeekOpenIntent intent;
  intent.source_viewport_id = Viewport(1);
  intent.profile_key = Profile(1);
  intent.anchor_saved_id = SavedId("saved-peek");
  intent.anchor_tab_id = Tab(anchor);
  intent.trigger.favorite_row_url = GURL("https://app.example.com/favorite");
  intent.trigger.source_last_committed_url =
      GURL("https://docs.example.com/current");
  intent.trigger.destination_url = GURL("https://different.example.net/page");
  intent.trigger.disposition = ui::mojom::WindowOpenDisposition::kCurrentTab;
  intent.trigger.source_is_primary_main_frame = true;
  intent.trigger.source_is_exact_displayed_favorite = true;
  intent.trigger.renderer_initiated = true;
  intent.trigger.initiated_by_link_click = true;
  intent.trigger.has_transient_user_activation = true;
  return intent;
}

TEST(PeekPromotionRollbackStagesTest,
     RestoresOrdinaryThenMovementThenOverlaysAndStopsOnFailure) {
  std::vector<std::string> order;
  EXPECT_TRUE(
      RunPeekPromotionRollbackStages(base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("ordinary");
                                           return true;
                                         },
                                         &order),
                                     base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("movement");
                                           return true;
                                         },
                                         &order),
                                     base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("overlays");
                                           return true;
                                         },
                                         &order)));
  EXPECT_EQ(order,
            (std::vector<std::string>{"ordinary", "movement", "overlays"}));

  order.clear();
  EXPECT_FALSE(
      RunPeekPromotionRollbackStages(base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("ordinary");
                                           return false;
                                         },
                                         &order),
                                     base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("movement");
                                           return true;
                                         },
                                         &order),
                                     base::BindOnce(
                                         [](std::vector<std::string> *order) {
                                           order->push_back("overlays");
                                           return true;
                                         },
                                         &order)));
  EXPECT_EQ(order, (std::vector<std::string>{"ordinary"}));
}

TEST_F(WorkspaceCoordinatorTest,
       PeekOpeningCommitsLivePlacementAndDismissesExactGeneration) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});

  std::optional<PeekOpenOutcome> opened;
  coordinator.OpenPeek(
      EligiblePeekIntent(),
      base::BindOnce([](std::optional<PeekOpenOutcome> *out,
                        PeekOpenOutcome value) { *out = value; },
                     &opened));
  ASSERT_EQ(opened, PeekOpenOutcome::kOpened);
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  const PeekRecord *opening = coordinator.state().FindPeek(target);
  ASSERT_NE(opening, nullptr);
  EXPECT_EQ(opening->phase, PeekPhase::kOpening);
  EXPECT_EQ(peek.last_destination, GURL("https://different.example.net/page"));

  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);
  const PeekRecord *live = coordinator.state().FindPeek(target);
  ASSERT_NE(live, nullptr);
  EXPECT_EQ(live->phase, PeekPhase::kLive);
  EXPECT_EQ(peek.placements[live->anchor], (PeekPlacement{Viewport(1)}));

  std::optional<PeekCommandOutcome> dismissed;
  coordinator.DismissPeek(
      PeekCommandTarget{Viewport(1), Profile(1), Tab(7), target.generation,
                        target.peek_tab_id},
      base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                        PeekCommandOutcome value) { *out = value; },
                     &dismissed));
  EXPECT_EQ(dismissed, PeekCommandOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindPeek(target), nullptr);
  ASSERT_FALSE(peek.retired.empty());
  EXPECT_EQ(peek.retired.back(), target);
  ExpectValid();
}

// A closed window is a fact. When its Live Peek's overlay cannot be parked (the
// window is already gone behind a busy queue, or its views are mid-teardown),
// the close still commits: the viewport record, its claims and the Peek all go,
// and the Peek host is retired.
TEST_F(WorkspaceCoordinatorTest, ClosingAWindowWithAnUnparkablePeekCommits) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);
  ASSERT_EQ(coordinator.state().FindPeek(target)->phase, PeekPhase::kLive);

  peek.placement_success = false;
  std::optional<Status> closed;
  coordinator.UnregisterViewport(
      Viewport(1), base::BindOnce([](std::optional<Status> *out,
                                     Status status) { *out = status; },
                                  &closed));
  EXPECT_EQ(closed, Status::kOk);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1)), nullptr);
  EXPECT_EQ(coordinator.state().FindPeek(target), nullptr);
  ASSERT_FALSE(peek.retired.empty());
  EXPECT_EQ(peek.retired.back(), target);
  // The closed window's claim is gone: the other window can show the tab.
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(7)),
            nullptr);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       PeekNavigationRequiresCompleteCurrentPlacementAndDestinationHost) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);

  PeekNavigationRequest within;
  within.target = PeekCommandTarget{Viewport(1), Profile(1), Tab(7),
                                    target.generation, target.peek_tab_id};
  within.destination = GURL("https://next.example.net/");
  coordinator.NavigatePeek(within);
  ASSERT_TRUE(peek.last_navigation_request);
  EXPECT_FALSE(peek.last_navigation_request->route_to_committed_space);

  PeekNavigationRequest routed = within;
  routed.route_to_committed_space = true;
  routed.destination_space_id = Space(1);
  routed.destination_host = HostHandle(1);
  coordinator.NavigatePeek(routed);
  EXPECT_TRUE(peek.last_navigation_request->route_to_committed_space);
  EXPECT_EQ(peek.last_navigation_request->destination_host, HostHandle(1));

  // The host is the coordinator's to resolve (the caller ships no host
  // snapshot), so a caller-named host is never trusted.
  routed.destination_host = HostHandle(99);
  coordinator.NavigatePeek(routed);
  EXPECT_EQ(peek.last_navigation_request->destination_host, HostHandle(1));
  EXPECT_EQ(peek.navigate_existing_calls, 3);
  ExpectValid();
}

// Unfavoriting (or a sync deletion of) the anchor of a Peek that is still
// Opening. Nothing is attached yet, so there is no placement to detach, and the
// transaction must not build one.
TEST_F(WorkspaceCoordinatorTest,
       UnfavoritingTheAnchorOfAnOpeningPeekCommitsAndKeepsTheLink) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  ASSERT_EQ(coordinator.state().FindPeek(target)->phase, PeekPhase::kOpening);
  peek.require_attached_old_placement = true;
  peek.recovery_url = GURL("https://clicked.example/");
  favorites.row_tab_id = Tab(7);
  favorites.row_favorite = true;
  favorites.live_favorite = true;

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(7), /*favorite=*/false,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_EQ(coordinator.state().FindPeek(target), nullptr);
  ASSERT_FALSE(peek.retired.empty());
  EXPECT_EQ(peek.retired.back(), target);
  // The clicked link is not lost with the cancelled Peek: it opens in the
  // space the anchor was shown in before the unfavorite committed.
  EXPECT_EQ(peek.opened_in_space_host, std::vector{HostHandle(1)});
  // The live move put tab 7 in the space host; the fake favorite backend does
  // not model the presentation host.
  presentation.host_tabs[HostHandle(1)].push_back(Tab(7));
  ExpectValid();
}

// Fixture: viewport 1 shows favourite tab 7 of Profile(1) with a live Peek over
// it; Space(1) is its committed space on host 1.
class PeekNavigationLandsTest : public WorkspaceCoordinatorTest {
protected:
  void SetUp() override {
    Add(Space(1), Profile(1));
    AddViewport(Viewport(1));
    presentation.host_tabs[HostHandle(1)] = {Tab(1)};
    presentation.host_active[HostHandle(1)] = Tab(1);
    presentation.favorites_tabs[Profile(1)] = {Tab(7)};
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(1));
    coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
    coordinator.OpenPeek(EligiblePeekIntent());
    ASSERT_TRUE(peek.last_creation);
    target_ = peek.last_creation->target();
    coordinator.CompletePeekOpening(target_,
                                    PeekResponseDecision::kCommitLive);
  }

  PeekNavigationRequest Request() const {
    PeekNavigationRequest request;
    request.target = PeekCommandTarget{Viewport(1), Profile(1), Tab(7),
                                       target_.generation,
                                       target_.peek_tab_id};
    request.destination = GURL("https://next.example.net/");
    return request;
  }

  PeekTarget target_;
};

TEST_F(PeekNavigationLandsTest, AnUnrelatedRebindDoesNotDropTheLink) {
  // A rebind of another space holds the coordinator across an async profile
  // load. The old synchronous gateway refused every Peek navigation while
  // any rebind was pending, and its caller had already consumed the click.
  Add(Space(2), Profile(1));
  coordinator.RebindSpaceProfile(Space(2), Profile(2));
  ASSERT_FALSE(profile_loader.requests.empty());
  const int before = peek.navigate_existing_calls;

  coordinator.NavigatePeek(Request());

  EXPECT_EQ(peek.navigate_existing_calls, before + 1);
  ASSERT_TRUE(peek.last_navigation_request);
  EXPECT_EQ(peek.last_navigation_request->destination,
            GURL("https://next.example.net/"));
  ExpectValid();
}

TEST_F(PeekNavigationLandsTest, ALoadThePeekRefusesOpensAsASpaceTab) {
  peek.navigate_existing_success = false;

  coordinator.NavigatePeek(Request());

  EXPECT_EQ(peek.opened_in_space_host, std::vector{HostHandle(1)});
  ExpectValid();
}

TEST_F(PeekNavigationLandsTest, ALinkFromADismissedPeekOpensAsASpaceTab) {
  PeekNavigationRequest stale = Request();
  stale.target.generation = target_.generation + 1;

  coordinator.NavigatePeek(stale);

  EXPECT_EQ(peek.opened_in_space_host, std::vector{HostHandle(1)});
  ExpectValid();
}

// A binding gone stale before the gateway ran names no viewport. The link still
// lands, in the window showing its anchor.
TEST_F(PeekNavigationLandsTest, ALinkWithNoViewportLandsWhereItsAnchorIsShown) {
  PeekNavigationRequest stale;
  stale.target.profile_key = Profile(1);
  stale.target.anchor_tab_id = Tab(7);
  stale.destination = GURL("https://next.example.net/");

  coordinator.NavigatePeek(stale);

  EXPECT_EQ(peek.opened_in_space_host, std::vector{HostHandle(1)});
  ExpectValid();
}

// The profile must match: a stale Peek's link never opens in a window on
// another profile (an Incognito Peek's link never reaches a durable window).
TEST_F(PeekNavigationLandsTest, ALinkWithNoViewportNeverCrossesProfiles) {
  PeekNavigationRequest stale;
  stale.target.profile_key = Profile(2);
  stale.destination = GURL("https://next.example.net/");

  coordinator.NavigatePeek(stale);

  EXPECT_TRUE(peek.opened_in_space_host.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SelectingSpaceHostSplitParksFavoritePeekWithoutRetiringIt) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(44), {Tab(1), Tab(2)}}};
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  const ProfileScopedAnchor anchor{Profile(1), Tab(7)};
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);
  ASSERT_EQ(peek.placements[anchor], (PeekPlacement{Viewport(1)}));

  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(1)});

  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            (std::make_optional<DisplayedPresentation>(DisplayedSplit{
                SplitIdOf(44),
                {DisplayedTab{Tab(1), false}, DisplayedTab{Tab(2), false}},
                0})));
  EXPECT_FALSE(peek.placements[anchor]);
  EXPECT_NE(coordinator.state().FindPeek(target), nullptr);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       PeekPromotionFailureReplaysReceiptBeforeSuccessfulAtomicCommit) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);

  const PeekCommandTarget command{Viewport(1), Profile(1), Tab(7),
                                  target.generation, target.peek_tab_id};
  peek.promotion_native_verified = false;
  std::optional<PeekCommandOutcome> failed;
  coordinator.PromotePeek(
      command, base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                                 PeekCommandOutcome value) { *out = value; },
                              &failed));
  EXPECT_EQ(failed, PeekCommandOutcome::kPromotionFailed);
  EXPECT_EQ(peek.undo_promotion_calls, 1);
  ASSERT_NE(coordinator.state().FindPeek(target), nullptr);
  EXPECT_EQ(coordinator.state().FindPeek(target)->phase, PeekPhase::kLive);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  peek.promotion_native_verified = true;
  std::optional<PeekCommandOutcome> promoted;
  coordinator.PromotePeek(
      command, base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                                 PeekCommandOutcome value) { *out = value; },
                              &promoted));
  EXPECT_EQ(promoted, PeekCommandOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindPeek(target), nullptr);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            std::make_optional<DisplayedPresentation>(
                DisplayedTab{target.peek_tab_id, false}));
  EXPECT_EQ(peek.retire_promoted_host_calls, 1);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       CreateSpaceForViewportPublishesOneAtomicRevision) {
  AddViewport(Viewport(1));
  projections.snapshots.clear();
  std::optional<CreateSpaceOutcome> outcome;
  bool callback_ran_before_publish = false;
  coordinator.CreateSpaceForViewport(
      Viewport(1), 7, CreateSeed(7),
      base::BindOnce(
          [](FakeProjectionSink *projections, bool *before_publish,
             std::optional<CreateSpaceOutcome> *out, CreateSpaceOutcome value) {
            *before_publish = projections->snapshots.empty();
            *out = value;
          },
          &projections, &callback_ran_before_publish, &outcome));

  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_TRUE(projections.snapshots.empty());
  profile_loader.CompleteNext(true);

  EXPECT_EQ(outcome, CreateSpaceOutcome::kCommitted);
  EXPECT_TRUE(callback_ran_before_publish);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  const WorkspaceSnapshot &snapshot = projections.snapshots.back();
  ASSERT_EQ(snapshot.spaces.size(), 1u);
  EXPECT_EQ(snapshot.spaces.front().id, Space(7));
  EXPECT_EQ(snapshot.spaces.front().profile_key, Profile(1));
  EXPECT_EQ(snapshot.spaces.front().name, "Exact name");
  EXPECT_EQ(snapshot.spaces.front().icon, "phosphor:briefcase");
  EXPECT_EQ(snapshot.spaces.front().theme_colors,
            (std::vector<std::string>{"#112233", "#445566"}));
  ASSERT_EQ(snapshot.viewports.size(), 1u);
  EXPECT_EQ(snapshot.viewports.front().committed_space_id, Space(7));
  EXPECT_FALSE(snapshot.viewports.front().displayed.has_value());
  ExpectValid();
}

// An unparseable catalog and a failed disk write are BOTH persistence refusals,
// and they need different words in front of a user: one is a bug report, the
// other is "free some space". Reporting the first as the second would send
// people looking at file permissions.
TEST_F(WorkspaceCoordinatorTest,
       CreateSpaceDistinguishesUnreadableCatalogFromAFailedWrite) {
  AddViewport(Viewport(1));
  projections.persistence_success = false;
  projections.persistence_refusal =
      CatalogPersistOutcome::kAuthorityUnestablished;
  std::optional<CreateSpaceOutcome> unreadable;
  coordinator.CreateSpaceForViewport(
      Viewport(1), 71, CreateSeed(7),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &unreadable));
  profile_loader.CompleteNext(true);
  EXPECT_EQ(unreadable, CreateSpaceOutcome::kCatalogUnreadable);

  // Same refusal at the sink, different cause: this one IS about the disk.
  projections.persistence_refusal = CatalogPersistOutcome::kWriteFailed;
  std::optional<CreateSpaceOutcome> write_failed;
  coordinator.CreateSpaceForViewport(
      Viewport(1), 72, CreateSeed(8),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &write_failed));
  profile_loader.CompleteNext(true);
  EXPECT_EQ(write_failed, CreateSpaceOutcome::kPersistenceFailed);

  // Neither refusal may leave catalog state behind.
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       CreateSpacePersistenceFailureRestoresPreparedPresentation) {
  AddViewport(Viewport(1));
  projections.snapshots.clear();
  projections.persistence_success = false;
  presentation.calls.clear();
  std::optional<CreateSpaceOutcome> outcome;

  coordinator.CreateSpaceForViewport(
      Viewport(1), 71, CreateSeed(7),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &outcome));
  profile_loader.CompleteNext(true);

  EXPECT_EQ(outcome, CreateSpaceOutcome::kPersistenceFailed);
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  EXPECT_TRUE(projections.snapshots.empty());
  ASSERT_EQ(projections.persistence_candidates.size(), 1u);
  ASSERT_EQ(projections.persistence_candidates.front().spaces.size(), 1u);
  // Replace-to-Landing is inverted against the exact old presentation when
  // the durable candidate is rejected; no prepared native effect is stranded.
  ASSERT_EQ(presentation.calls.size(), 1u);
  EXPECT_FALSE(presentation.calls[0].target_host);
  EXPECT_EQ(presentation.detach_calls, (std::vector{Viewport(1)}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       CreateSpacePersistenceFailureRestoresExactLandingReceipt) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_FALSE(
      coordinator.state().FindViewport(Viewport(1))->displayed.has_value());

  // The old host gains an eligible active tab without changing this
  // viewport's committed Landing. Rollback must replay Landing exactly; a
  // fresh best-match resolution would attach tab 1 behind authority's back.
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  projections.persistence_success = false;
  presentation.calls.clear();
  std::optional<CreateSpaceOutcome> outcome;

  coordinator.CreateSpaceForViewport(
      Viewport(1), 72, CreateSeed(7),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &outcome));
  profile_loader.CompleteNext(true);

  EXPECT_EQ(outcome, CreateSpaceOutcome::kPersistenceFailed);
  ASSERT_EQ(presentation.calls.size(), 1u);
  EXPECT_EQ(presentation.detach_calls.back(), Viewport(1));
  EXPECT_FALSE(presentation.displayed[Viewport(1)].has_value());
  EXPECT_FALSE(
      coordinator.state().FindViewport(Viewport(1))->displayed.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       CreateSpacePersistenceFailureAndFailedInverseDegradesOldClaim) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  projections.persistence_success = false;
  projections.snapshots.clear();
  presentation.calls.clear();
  presentation.fail_on_call = 2u;
  std::optional<CreateSpaceOutcome> outcome;

  coordinator.CreateSpaceForViewport(
      Viewport(1), 73, CreateSeed(7),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &outcome));
  profile_loader.CompleteNext(true);

  EXPECT_EQ(outcome, CreateSpaceOutcome::kPersistenceFailed);
  ASSERT_EQ(presentation.calls.size(), 2u);
  const ViewportRecord *viewport =
      coordinator.state().FindViewport(Viewport(1));
  ASSERT_NE(viewport, nullptr);
  EXPECT_FALSE(viewport->displayed.has_value());
  EXPECT_EQ(viewport->native_presentation_verification,
            NativePresentationVerification::kVerified);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_FALSE(projections.snapshots.back().viewports.front().displayed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       CreateSpaceFailureBoundariesPublishNoCatalogProjection) {
  AddViewport(Viewport(1));
  projections.snapshots.clear();
  std::optional<CreateSpaceOutcome> outcome;
  const auto callback = [](std::optional<CreateSpaceOutcome> *out,
                           CreateSpaceOutcome value) { *out = value; };

  profile_loader.profile_exists = false;
  coordinator.CreateSpaceForViewport(Viewport(1), 10, CreateSeed(10),
                                     base::BindOnce(callback, &outcome));
  EXPECT_EQ(outcome, CreateSpaceOutcome::kInvalidRequest);
  EXPECT_TRUE(profile_loader.requests.empty());
  EXPECT_TRUE(projections.snapshots.empty());
  profile_loader.profile_exists = true;
  outcome.reset();

  coordinator.CreateSpaceForViewport(Viewport(1), 1, CreateSeed(1),
                                     base::BindOnce(callback, &outcome));
  profile_loader.CompleteNext(false);
  EXPECT_EQ(outcome, CreateSpaceOutcome::kProfileLoadFailed);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());

  outcome.reset();
  presentation.fail_next = true;
  coordinator.CreateSpaceForViewport(Viewport(1), 2, CreateSeed(2),
                                     base::BindOnce(callback, &outcome));
  profile_loader.CompleteNext(true);
  EXPECT_EQ(outcome, CreateSpaceOutcome::kPresentationFailed);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());

  outcome.reset();
  presentation.unexpected_display_next = true;
  coordinator.CreateSpaceForViewport(Viewport(1), 3, CreateSeed(3),
                                     base::BindOnce(callback, &outcome));
  profile_loader.CompleteNext(true);
  EXPECT_EQ(outcome, CreateSpaceOutcome::kPresentationFailed);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());

  outcome.reset();
  coordinator.CreateSpaceForViewport(Viewport(1), 4, CreateSeed(4),
                                     base::BindOnce(callback, &outcome));
  coordinator.CancelCreateSpaceForViewport(Viewport(1), 5);
  EXPECT_FALSE(outcome.has_value());
  coordinator.CancelCreateSpaceForViewport(Viewport(1), 4);
  EXPECT_EQ(outcome, CreateSpaceOutcome::kCancelled);
  profile_loader.CompleteNext(true);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       DestroyedViewportAndStaleCreateCompletionPublishNothing) {
  AddViewport(Viewport(1));
  projections.snapshots.clear();
  std::optional<CreateSpaceOutcome> outcome;
  coordinator.CreateSpaceForViewport(
      Viewport(1), 9, CreateSeed(9),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &outcome));
  coordinator.UnregisterViewport(Viewport(1));
  EXPECT_EQ(outcome, CreateSpaceOutcome::kCancelled);
  projections.snapshots.clear();

  profile_loader.CompleteNext(true);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       InitializeCatalogPublishesOnceInSeedOrderAndRejectsReplay) {
  std::optional<Status> status;
  coordinator.InitializeCatalog(
      {SpaceSeed{
           Space(2), Profile(1), "Two", "icon-2", {"#112233"}, 0.5, 1, 0.25},
       SpaceSeed{Space(1), Profile(2), "One", "icon-1"}}, CatalogOrigin::kLoaded,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));

  EXPECT_EQ(status, Status::kOk);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  const WorkspaceSnapshot &snapshot = projections.snapshots.back();
  EXPECT_EQ(snapshot.revision, 1u);
  ASSERT_EQ(snapshot.spaces.size(), 2u);
  EXPECT_EQ(snapshot.spaces[0].id, Space(2));
  EXPECT_EQ(snapshot.spaces[1].id, Space(1));
  EXPECT_EQ(snapshot.spaces[0].name, "Two");
  EXPECT_EQ(snapshot.spaces[0].theme_colors,
            (std::vector<std::string>{"#112233"}));
  EXPECT_EQ(snapshot.spaces[0].theme_translucency, 0.25);

  status.reset();
  coordinator.InitializeCatalog(
      {}, CatalogOrigin::kLoaded, base::BindOnce(
              [](std::optional<Status> *out, Status value) { *out = value; },
              &status));
  EXPECT_EQ(status, Status::kAlreadyExists);
  EXPECT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       InitializeCatalogAcceptsAndPublishesLegitimatelyEmptyCatalog) {
  std::optional<Status> status;
  coordinator.InitializeCatalog(
      {}, CatalogOrigin::kLoaded, base::BindOnce(
              [](std::optional<Status> *out, Status value) { *out = value; },
              &status));

  EXPECT_EQ(status, Status::kOk);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(projections.snapshots.front().revision, 1u);
  EXPECT_TRUE(projections.snapshots.front().spaces.empty());

  status.reset();
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(9), Profile(1), "Fictional", "home"}}, CatalogOrigin::kLoaded,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));
  EXPECT_EQ(status, Status::kAlreadyExists);
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  ExpectValid();
}

// The first-run catalog exists nowhere but memory. It is written inside the
// init transaction, not left to the write-behind flush that a crash could beat.
TEST_F(WorkspaceCoordinatorTest, MintedCatalogIsWrittenBeforeItCommits) {
  std::optional<Status> status;
  projections.persist_hook = base::BindRepeating(
      [](FakeProjectionSink *sink, const WorkspaceSnapshot &) {
        // Nothing is published before the write answers.
        EXPECT_TRUE(sink->snapshots.empty());
        return true;
      },
      &projections);
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(1), Profile(1), "Personal", "home"}},
      CatalogOrigin::kMinted,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));
  EXPECT_EQ(status, Status::kOk);
  ASSERT_EQ(projections.persistence_candidates.size(), 1u);
  ASSERT_EQ(projections.persistence_candidates.front().spaces.size(), 1u);
  EXPECT_EQ(projections.persistence_candidates.front().spaces.front().id,
            Space(1));
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(coordinator.state().Snapshot().spaces.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, MintedCatalogWhoseWriteFailsCommitsNothing) {
  projections.persistence_success = false;
  std::optional<Status> status;
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(1), Profile(1), "Personal", "home"}},
      CatalogOrigin::kMinted,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));
  EXPECT_EQ(status, Status::kPersistenceFailed);
  EXPECT_EQ(projections.persistence_candidates.size(), 1u);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, LoadedCatalogIsNotRewritten) {
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(1), Profile(1), "Personal", "home"}},
      CatalogOrigin::kLoaded);
  EXPECT_TRUE(projections.persistence_candidates.empty());
  EXPECT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, HydratedCatalogSelectsWithoutPerSpaceAdd) {
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(7), Profile(2), "Hydrated", "seed"}}, CatalogOrigin::kLoaded);
  AddViewport(Viewport(1));
  projections.snapshots.clear();

  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(7),
      base::BindOnce([](std::optional<SelectionOutcome> *out,
                        SelectionOutcome value) { *out = value; },
                     &outcome));
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(2));
  CompleteSelectionWithHost(HostHandle(7));

  EXPECT_EQ(outcome, SelectionOutcome::kCommitted);
  ASSERT_NE(coordinator.state().CommittedSpace(Viewport(1)), nullptr);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(7));
  EXPECT_EQ(coordinator.state().Snapshot().spaces.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RejectedHydrationAcceptsCleanFallbackAndNeverStaysEmpty) {
  std::optional<Status> status;
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(1), Profile(1)}, SpaceSeed{Space(1), Profile(2)}}, CatalogOrigin::kLoaded,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));
  EXPECT_EQ(status, Status::kAlreadyExists);
  EXPECT_TRUE(coordinator.state().Snapshot().spaces.empty());

  status.reset();
  coordinator.InitializeCatalog(
      {SpaceSeed{Space(9), Profile(1), "Personal", "home"}}, CatalogOrigin::kLoaded,
      base::BindOnce(
          [](std::optional<Status> *out, Status value) { *out = value; },
          &status));
  EXPECT_EQ(status, Status::kOk);
  ASSERT_EQ(coordinator.state().Snapshot().spaces.size(), 1u);
  EXPECT_EQ(coordinator.state().Snapshot().spaces.front().id, Space(9));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, CatalogMetadataAndOrderOpsPublishCoherently) {
  coordinator.InitializeCatalog({SpaceSeed{Space(3), Profile(1), "Three", "3"},
                                 SpaceSeed{Space(1), Profile(1), "One", "1"},
                                 SpaceSeed{Space(2), Profile(1), "Two", "2"}}, CatalogOrigin::kLoaded);
  projections.snapshots.clear();

  coordinator.RenameSpace(Space(1), "Renamed");
  coordinator.SetSpaceIcon(Space(1), "new-icon");
  coordinator.SetSpaceTheme(Space(1), {"#abcdef", "#123456"}, 0.75, 1, 0.6);
  coordinator.ReorderSpace(Space(2), 0);

  ASSERT_EQ(projections.snapshots.size(), 4u);
  const WorkspaceSnapshot &snapshot = projections.snapshots.back();
  ASSERT_EQ(snapshot.spaces.size(), 3u);
  EXPECT_EQ(snapshot.spaces[0].id, Space(2));
  EXPECT_EQ(snapshot.spaces[1].id, Space(3));
  EXPECT_EQ(snapshot.spaces[2].id, Space(1));
  EXPECT_EQ(snapshot.spaces[2].name, "Renamed");
  EXPECT_EQ(snapshot.spaces[2].icon, "new-icon");
  EXPECT_EQ(snapshot.spaces[2].theme_colors,
            (std::vector<std::string>{"#abcdef", "#123456"}));
  EXPECT_EQ(snapshot.spaces[2].theme_grain, 0.75);
  EXPECT_EQ(snapshot.spaces[2].theme_appearance, 1);
  EXPECT_EQ(snapshot.spaces[2].theme_translucency, 0.6);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ReorderSpaceBeforeRefusesAVanishedAnchor) {
  coordinator.InitializeCatalog({SpaceSeed{Space(1), Profile(1), "One", "1"},
                                 SpaceSeed{Space(2), Profile(1), "Two", "2"}},
                                CatalogOrigin::kLoaded);
  projections.persistence_candidates.clear();
  projections.snapshots.clear();
  std::vector<Status> results;
  const auto record = [&results]() {
    return base::BindOnce(
        [](std::vector<Status> *out, Status status) { out->push_back(status); },
        &results);
  };

  coordinator.ReorderSpaceBefore(Space(2), Space(9), record());
  EXPECT_EQ(results, (std::vector<Status>{Status::kNotFound}));
  EXPECT_TRUE(projections.persistence_candidates.empty());
  EXPECT_TRUE(projections.snapshots.empty());

  coordinator.ReorderSpaceBefore(Space(2), Space(1), record());
  EXPECT_EQ(results, (std::vector<Status>{Status::kNotFound, Status::kOk}));
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(projections.snapshots.back().spaces[0].id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, UnchangedCatalogMetadataWritesNothing) {
  coordinator.InitializeCatalog({SpaceSeed{Space(1), Profile(1), "One", "1"},
                                 SpaceSeed{Space(2), Profile(1), "Two", "2"}}, CatalogOrigin::kLoaded);
  projections.persistence_candidates.clear();
  projections.snapshots.clear();
  std::vector<Status> results;
  const auto record = [&results]() {
    return base::BindOnce(
        [](std::vector<Status> *out, Status status) { out->push_back(status); },
        &results);
  };

  coordinator.RenameSpace(Space(1), "One", record());
  coordinator.SetSpaceIcon(Space(1), "1", record());
  coordinator.ReorderSpace(Space(1), 0, record());

  EXPECT_EQ(results,
            (std::vector<Status>{Status::kOk, Status::kOk, Status::kOk}));
  EXPECT_TRUE(projections.persistence_candidates.empty());
  EXPECT_TRUE(projections.snapshots.empty());

  coordinator.RenameSpace(Space(1), "Changed", record());
  EXPECT_EQ(projections.persistence_candidates.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SetFavoritePromotesLiveBeforeDurableMoveAndPublishesOnce) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  coordinator.SetFocusedViewport(Viewport(1));
  favorites.ResetCalls();
  projections.snapshots.clear();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome),
      SavedId("sibling"));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_EQ(favorites.calls, (std::vector<std::string>{
                                 "resolve", "prepare_favorites",
                                 "begin_suppression", "move_live_to_favorites",
                                 "move_row_to_favorites", "end_suppression"}));
  ASSERT_TRUE(favorites.last_target_placement);
  EXPECT_EQ(favorites.last_target_placement->before_saved_id, "sibling");
  EXPECT_TRUE(favorites.row_favorite);
  EXPECT_TRUE(favorites.live_favorite);
  EXPECT_TRUE(favorites.last_move_activated);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SetFavoriteRejectsCommitWhenFocusedTargetActivationIsUnverified) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  favorites.activation_success = false;
  favorites.ResetCalls();
  projections.snapshots.clear();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kLiveMoveFailed);
  EXPECT_TRUE(favorites.last_move_activated);
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_TRUE(projections.snapshots.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       ExternallyCommittedFavoriteRowStillRehomesLiveInstance) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  favorites.row_favorite = true;
  favorites.live_favorite = false;
  favorites.ResetCalls();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{
                "resolve", "prepare_favorites", "begin_suppression",
                "move_live_to_favorites", "end_suppression"}));
  EXPECT_TRUE(favorites.row_favorite);
  EXPECT_TRUE(favorites.live_favorite);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SetFavoriteDemotesLiveBeforeDurableMoveAndRerecordsDisplay) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(1)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  coordinator.SelectTab(Viewport(1), Target(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(1));
  favorites.row_favorite = true;
  favorites.live_favorite = true;
  favorites.ResetCalls();
  projections.snapshots.clear();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/false,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{"resolve", "prepare_space",
                                      "begin_suppression", "move_live_to_space",
                                      "move_row_to_space", "end_suppression"}));
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_FALSE(favorites.live_favorite);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SetFavoriteLiveMoveFailureLeavesAuthoritiesAndPushesSnapback) {
  Add(Space(1), Profile(1));
  favorites.live_move_success = false;
  projections.snapshots.clear();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kLiveMoveFailed);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{
                "resolve", "prepare_favorites", "begin_suppression",
                "move_live_to_favorites", "end_suppression", "sync_saved"}));
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_EQ(favorites.sync_count, 1);
  EXPECT_TRUE(projections.snapshots.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SetFavoriteDurableFailureUndoesLiveMoveBeforeSnapback) {
  Add(Space(1), Profile(1));
  favorites.durable_success = false;
  const size_t original_index = favorites.live_index;
  const FavoriteHostSelectionReceipt original_source_selection =
      favorites.source_selection;
  const FavoriteHostSelectionReceipt original_target_selection =
      favorites.target_selection;

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kDurableMutationFailed);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{
                "resolve", "prepare_favorites", "begin_suppression",
                "move_live_to_favorites", "move_row_to_favorites",
                "undo_live_move", "end_suppression", "sync_saved"}));
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_EQ(favorites.live_index, original_index);
  EXPECT_EQ(favorites.source_selection, original_source_selection);
  EXPECT_EQ(favorites.target_selection, original_target_selection);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FavoriteRollbackFailureFailsClosedWithoutSplitOwnership) {
  Add(Space(1), Profile(1));
  favorites.durable_success = false;
  favorites.undo_success = false;

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/true,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kRollbackFailed);
  EXPECT_FALSE(favorites.suppressed);
  EXPECT_EQ(favorites.sync_count, 1);
  EXPECT_EQ(
      favorites.calls,
      (std::vector<std::string>{
          "resolve", "prepare_favorites", "begin_suppression",
          "move_live_to_favorites", "move_row_to_favorites", "undo_live_move",
          "recover_live_to_durable", "end_suppression", "sync_saved"}));
  EXPECT_EQ(favorites.row_favorite, favorites.live_favorite);
  ExpectValid();
}

// Favoriting moves the tab out of its space host, which dissolves a host split
// it is a pane of. The displayed split closes first through the one split
// gateway (native single pane verified, host split removed, published); the
// favorite transaction then moves a single tab.
class WorkspaceFavoriteSplitPaneTest : public WorkspaceCoordinatorTest {
 protected:
  void SetUp() override {
    WorkspaceCoordinatorTest::SetUp();
    Add(Space(1), Profile(1));
    AddViewport(Viewport(1));
    presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
    presentation.host_active[HostHandle(1)] = Tab(1);
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(1));
    coordinator.CreateSplit(Viewport(1), Target(2));
    split = std::get<DisplayedSplit>(
        *coordinator.state().FindViewport(Viewport(1))->displayed);
    ASSERT_EQ(presentation.host_splits[HostHandle(1)].size(), 1u);
    favorites.ResetCalls();
  }

  std::optional<FavoriteMutationOutcome> Favorite(const TabId &tab) {
    favorites.row_tab_id = tab;
    std::optional<FavoriteMutationOutcome> outcome;
    coordinator.SetFavorite(
        Saved(1), tab, /*favorite=*/true,
        base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                          FavoriteMutationOutcome value) { *out = value; },
                       &outcome));
    return outcome;
  }

  DisplayedSplit split;
};

TEST_F(WorkspaceFavoriteSplitPaneTest, TheActivePaneLeavesTheSplitThenBecomesFavorite) {
  const TabId active = split.panes[split.active_pane].tab_id;
  EXPECT_EQ(Favorite(active), FavoriteMutationOutcome::kCommitted);
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  const ViewportRecord *viewport = coordinator.state().FindViewport(Viewport(1));
  ASSERT_TRUE(viewport->displayed);
  ASSERT_TRUE(std::holds_alternative<DisplayedTab>(*viewport->displayed));
  EXPECT_EQ(std::get<DisplayedTab>(*viewport->displayed),
            (DisplayedTab{active, /*is_favorite=*/true}));
  EXPECT_TRUE(favorites.live_favorite);
  ExpectValid();
}

TEST_F(WorkspaceFavoriteSplitPaneTest, TheOtherPaneLeavesTheViewportOnTheActivePane) {
  const TabId active = split.panes[split.active_pane].tab_id;
  const TabId other = split.panes[1 - split.active_pane].tab_id;
  EXPECT_EQ(Favorite(other), FavoriteMutationOutcome::kCommitted);
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  const ViewportRecord *viewport = coordinator.state().FindViewport(Viewport(1));
  ASSERT_TRUE(viewport->displayed);
  EXPECT_EQ(std::get<DisplayedTab>(*viewport->displayed),
            (DisplayedTab{active, /*is_favorite=*/false}));
  ExpectValid();
}

TEST_F(WorkspaceFavoriteSplitPaneTest, AFailedSplitCloseMovesNothing) {
  presentation.fail_next = true;
  EXPECT_EQ(Favorite(split.panes[split.active_pane].tab_id),
            FavoriteMutationOutcome::kLiveMoveFailed);
  EXPECT_FALSE(std::ranges::contains(favorites.calls, "move_live_to_favorites"));
  EXPECT_FALSE(std::ranges::contains(favorites.calls, "move_row_to_favorites"));
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_FALSE(favorites.row_favorite);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveFavoriteDemotesThenRemoves) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(1)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  coordinator.SelectTab(Viewport(1), Target(1));
  favorites.row_favorite = true;
  favorites.live_favorite = true;
  favorites.ResetCalls();
  projections.snapshots.clear();

  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.RemoveSavedRow(
      Saved(1), Tab(1),
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{"resolve", "prepare_space",
                                      "begin_suppression", "move_live_to_space",
                                      "remove_row", "end_suppression"}));
  EXPECT_TRUE(favorites.row_removed);
  EXPECT_FALSE(favorites.live_favorite);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

// A generated multi-space, multi-viewport sequence (docs/tab-model.md): every
// production command against shared hosts, with tabs closing underneath,
// checked by the native/logical oracle after each step.
TEST_F(WorkspaceCoordinatorTest, GeneratedMultiSpaceSequenceKeepsTheOracle) {
  favorites.prepared_hosts[Space(2)] = HostHandle(2);
  favorites.prepared_hosts[Space(3)] = HostHandle(3);
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  Add(Space(3), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  for (int host = 1; host <= 3; ++host) {
    presentation.host_tabs[HostHandle(host)] = {Tab(host * 10 + 1),
                                                Tab(host * 10 + 2),
                                                Tab(host * 10 + 3)};
    presentation.host_active[HostHandle(host)] = Tab(host * 10 + 1);
  }
  const auto drain = [&] {
    while (!profile_loader.requests.empty() || !hosts.requests.empty()) {
      while (!profile_loader.requests.empty()) {
        profile_loader.CompleteNext(true);
      }
      if (!hosts.requests.empty()) {
        const SpaceId space = hosts.requests.front().space_id;
        const int index = space == Space(1) ? 1 : space == Space(2) ? 2 : 3;
        hosts.CompleteNext(hosts.MatchingHost(HostHandle(index)));
      }
    }
  };
  for (int seed = 1; seed <= 20; ++seed) {
    std::minstd_rand random(seed);
    for (int step = 0; step < 150; ++step) {
      const ViewportId viewport = Viewport(1 + random() % 2);
      const int space = 1 + random() % 3;
      const int tab = space * 10 + 1 + random() % 3;
      switch (random() % 9) {
        case 0:
          coordinator.SelectSpace(viewport, Space(space));
          drain();
          break;
        case 1:
        case 2:
          coordinator.SelectTab(viewport, TabTarget{Profile(1), Tab(tab)});
          break;
        case 3:
          coordinator.SetFocusedViewport(viewport);
          break;
        case 4:
          coordinator.RefreshPresentation(viewport);
          break;
        case 5:
          coordinator.CreateSplit(viewport, TabTarget{Profile(1), Tab(tab)});
          break;
        case 6:
          coordinator.CloseSplit(viewport, TabTarget{Profile(1), Tab(tab)});
          break;
        case 7: {
          // Chromium closes a tab, then refreshes every viewport (the
          // TabStripModel observer path); a later step reopens it.
          std::vector<TabId> &strip =
              presentation.host_tabs[HostHandle(space)];
          const auto it = std::ranges::find(strip, Tab(tab));
          if (it != strip.end() && strip.size() > 1) {
            strip.erase(it);
            if (presentation.host_active[HostHandle(space)] == Tab(tab)) {
              presentation.host_active[HostHandle(space)] = strip.front();
            }
            std::erase_if(presentation.host_splits[HostHandle(space)],
                          [&](const auto &split) {
                            return std::ranges::contains(split.tabs, Tab(tab));
                          });
          } else if (it == strip.end()) {
            strip.push_back(Tab(tab));
          }
          coordinator.RefreshPresentation(Viewport(1));
          coordinator.RefreshPresentation(Viewport(2));
          break;
        }
        case 8:
          coordinator.SetFavorite(Saved(1), Tab(11), random() % 2 == 0);
          break;
      }
      ExpectValid();
      ASSERT_FALSE(HasFailure()) << "seed " << seed << " step " << step;
    }
  }
}

TEST_F(WorkspaceCoordinatorTest, DelayedHappyPathCommitsOnceReady) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce(
          [](std::vector<SelectionOutcome> *values, SelectionOutcome outcome) {
            values->push_back(outcome);
          },
          &outcomes));

  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  CompleteSelectionWithHost(HostHandle(11));

  ASSERT_EQ(outcomes.size(), 1u);
  EXPECT_EQ(outcomes[0], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(11));
  EXPECT_EQ(presentation.focused, std::vector{Viewport(1)});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, HostTeardownUnbindIsIncarnationSafe) {
  Add(Space(1), Profile(1));

  std::optional<Status> status;
  auto record = [&status] {
    status.reset();
    return base::BindOnce(
        [](std::optional<Status> *out, Status value) { *out = value; },
        &status);
  };
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1), record());
  ASSERT_EQ(status, Status::kOk);
  ASSERT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(1));

  coordinator.UnbindHost(Space(1), HostHandle(2), record());
  EXPECT_EQ(status, Status::kStaleRequest);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(1));

  coordinator.UnbindHost(Space(1), HostHandle(1), record());
  ASSERT_EQ(status, Status::kOk);
  EXPECT_FALSE(coordinator.state().FindSpace(Space(1))->host.has_value());

  coordinator.BindHost(Space(1), Profile(1), HostHandle(2), record());
  ASSERT_EQ(status, Status::kOk);
  coordinator.UnbindHost(Space(1), HostHandle(1), record());
  EXPECT_EQ(status, Status::kStaleRequest);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SupersededProfileCompletionIsHarmless) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  std::vector<SelectionOutcome> outcomes;
  auto record = [&] {
    return base::BindOnce(
        [](std::vector<SelectionOutcome> *values, SelectionOutcome outcome) {
          values->push_back(outcome);
        },
        &outcomes);
  };
  coordinator.SelectSpace(Viewport(1), Space(1), record());
  coordinator.SelectSpace(Viewport(1), Space(2), record());

  ASSERT_EQ(outcomes, std::vector{SelectionOutcome::kSuperseded});
  profile_loader.CompleteNext(true);
  EXPECT_TRUE(hosts.requests.empty());
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  EXPECT_EQ(hosts.requests.front().space_id, Space(2));
  PreparedHost host = hosts.MatchingHost(HostHandle(22));
  hosts.CompleteNext(host);

  ASSERT_EQ(outcomes.size(), 2u);
  EXPECT_EQ(outcomes[1], SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ValidStaleHostCompletionIsRetainedNotShown) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.front().space_id, Space(1));

  coordinator.SelectSpace(Viewport(1), Space(2));
  PreparedHost old_host = hosts.MatchingHost(HostHandle(10));
  hosts.CompleteNext(old_host);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(10));
  EXPECT_TRUE(presentation.calls.empty());

  profile_loader.CompleteNext(true);
  PreparedHost current_host = hosts.MatchingHost(HostHandle(20));
  hosts.CompleteNext(current_host);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(20));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FailedReplacementPreservesOldCommitAndView) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(1));

  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(2),
      base::BindOnce([](std::optional<SelectionOutcome> *out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  presentation.fail_next = true;
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(2)));

  EXPECT_EQ(outcome, SelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       TwoViewportsCommitSameSpaceWithDifferentDisplayedTabs) {
  // Multi-window same-space: the space is shared; the displayed TAB is the
  // exclusive claim. The second viewport's commit skips the first viewport's
  // tab and lands on the nearest unclaimed one.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);

  std::optional<SelectionOutcome> first;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome> *out,
                        SelectionOutcome result) { *out = result; },
                     &first));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(first, SelectionOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  std::optional<SelectionOutcome> second;
  coordinator.SelectSpace(
      Viewport(2), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome> *out,
                        SelectionOutcome result) { *out = result; },
                     &second));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(second, SelectionOutcome::kCommitted);

  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(2))->id, Space(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  EXPECT_EQ(presentation.attached[Viewport(2)], HostHandle(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SelectTabTransfersClaimAndPublishesBothRecordsOnce) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  projections.snapshots.clear();
  const uint64_t revision_before = coordinator.state().revision();
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(1),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.detach_calls.back(), Viewport(1));
  EXPECT_EQ(coordinator.state().revision(), revision_before + 1);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectRemoteActive(Viewport(1), RemoteDisplay(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(2));
  // The derived overlay carries no claim.
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->all_displayed_tabs()
                .size(),
            0u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       TransferAttachFailureRestoresLoserWholeAndChangesNoState) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  // With the whole split claimed, viewport 2 commits to Landing.
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));
  const WorkspaceSnapshot before = coordinator.state().Snapshot();
  projections.snapshots.clear();

  presentation.fail_next = true;
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));

  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().Snapshot(), before);
  EXPECT_TRUE(projections.snapshots.empty());
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(1));
  ASSERT_GE(presentation.calls.size(), 2u);
  const auto &restore = presentation.calls.back();
  EXPECT_EQ(restore.viewport_id, Viewport(1));
  EXPECT_EQ(restore.target_tab, Tab(1));
  EXPECT_TRUE(restore.require_target);
  EXPECT_EQ(presentation.displayed[Viewport(1)],
            std::make_optional(DisplayedTab{Tab(1), false}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FailedClaimRollbackDegradesLoserToLandingWithoutClaims) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  const DisplayedTab remembered =
      *coordinator.state().LastDisplayedForSpace(Viewport(1), Space(1));
  projections.snapshots.clear();

  // Winner attach fails, then the legitimate loser restore also fails (for
  // example because its contents died). The transaction must fail closed.
  presentation.fail_next_calls = 2;
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  const ViewportRecord *loser = coordinator.state().FindViewport(Viewport(1));
  ASSERT_NE(loser, nullptr);
  EXPECT_FALSE(loser->displayed);
  EXPECT_TRUE(loser->all_displayed_tabs().empty());
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1)),
            nullptr);
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(2)),
            nullptr);
  EXPECT_EQ(*coordinator.state().LastDisplayedForSpace(Viewport(1), Space(1)),
            remembered);
  EXPECT_FALSE(presentation.displayed[Viewport(1)]);
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RemoteActiveOnwardTransferChainAndBringItHereRoundTrip) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  AddViewport(Viewport(3));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(3), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  coordinator.SelectTab(Viewport(2), Target(1)); // A -> B
  ExpectRemoteActive(Viewport(1), RemoteDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(2));

  coordinator.SelectTab(Viewport(3), Target(1)); // B -> C
  ExpectRemoteActive(Viewport(2), RemoteDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(3));
  // A's older overlay remains valid because C now owns the claim.
  ExpectRemoteActive(Viewport(1), RemoteDisplay(1));

  // The overlay's existing tab-select event is an ordinary SelectTab, so
  // clicking "Bring it here" in A transfers C -> A.
  coordinator.SelectTab(Viewport(1), Target(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectRemoteActive(Viewport(3), RemoteDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabAttachesRecordsAndFollowsFocus) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(1)}));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Target(3),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(3));
  const FakePresentationBackend::ReplaceCall &call = presentation.calls.back();
  EXPECT_EQ(call.target_tab, Tab(3));
  EXPECT_TRUE(call.require_target);
  // Host activation follows the focused viewport's selection.
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(3)}));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(3));

  // An UNFOCUSED viewport's selection updates its displayed tab without
  // touching host activation.
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  const size_t activations_before = hosts.activated.size();
  std::optional<TabSelectionOutcome> unfocused;
  coordinator.SelectTab(
      Viewport(2), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &unfocused));
  EXPECT_EQ(unfocused, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  EXPECT_EQ(hosts.activated.size(), activations_before);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabFailsClosed) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  const auto record = [](std::optional<TabSelectionOutcome> *out) {
    return base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                             TabSelectionOutcome result) { *out = result; },
                          out);
  };

  // Unknown viewport / uncommitted viewport / missing tab.
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(Viewport(9), Target(1), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kInvalidRequest);
  AddViewport(Viewport(2));
  coordinator.SelectTab(Viewport(2), Target(1), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kInvalidRequest);
  coordinator.SelectTab(Viewport(1), Target(9), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);

  // A native replace failure leaves logical state unchanged.
  presentation.fail_next = true;
  coordinator.SelectTab(Viewport(1), Target(2), record(&outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshFallsBackWhenDisplayedTabCloses) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));

  // Viewport 2's displayed tab closes; the host's active tab (Tab(1)) is
  // displayed by viewport 1, so the unfocused refresh falls back to the
  // nearest unclaimed tab and records it.
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(3)};
  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(2), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(3));
  ExpectValid();
}

// The content-engine gateway: one serialized effect, committed as the same
// presentation, that fails closed exactly as a replace does.
TEST_F(WorkspaceCoordinatorTest, ContentEngineSwitchRefusalsNeverRunTheEffect) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);

  int runs = 0;
  std::optional<RefreshOutcome> outcome;
  const auto request = [&](const ViewportId &viewport, const TabId &tab) {
    outcome.reset();
    coordinator.SwitchContentEngine(
        viewport, tab,
        base::BindOnce(
            [](int *runs) {
              ++*runs;
              return ContentEngineEffectResult::kApplied;
            },
            &runs),
        base::BindOnce(
            [](std::optional<RefreshOutcome> *out, RefreshOutcome o) {
              *out = o;
            },
            &outcome));
  };

  request(Viewport(2), Tab(1));
  EXPECT_EQ(outcome, RefreshOutcome::kInvalidRequest);
  request(Viewport(1), Tab(1));
  EXPECT_EQ(outcome, RefreshOutcome::kNoCommittedSpace);

  coordinator.SelectSpace(Viewport(1), Space(1));
  request(Viewport(1), Tab(1));
  EXPECT_EQ(outcome, RefreshOutcome::kSkippedPendingSelection);
  CompleteSelectionWithHost(HostHandle(1));

  // A tab this viewport doesn't display has no pane to swap.
  request(Viewport(1), Tab(2));
  EXPECT_EQ(outcome, RefreshOutcome::kInvalidRequest);
  EXPECT_EQ(runs, 0);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ContentEngineSwitchKeepsThePresentation) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  const auto displayed = coordinator.state().FindViewport(Viewport(1))->displayed;
  ASSERT_EQ(displayed, SpaceDisplay(1));

  std::optional<RefreshOutcome> outcome;
  coordinator.SwitchContentEngine(
      Viewport(1), Tab(1),
      base::BindOnce([] { return ContentEngineEffectResult::kApplied; }),
      base::BindOnce(
          [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
          &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed, displayed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ContentEngineRollbackLeavesThePresentation) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  std::optional<RefreshOutcome> outcome;
  coordinator.SwitchContentEngine(
      Viewport(1), Tab(1),
      base::BindOnce([] { return ContentEngineEffectResult::kRolledBack; }),
      base::BindOnce(
          [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
          &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ContentEngineLostPaneFailsClosedToLanding) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  std::optional<RefreshOutcome> outcome;
  coordinator.SwitchContentEngine(
      Viewport(1), Tab(1),
      base::BindOnce([] { return ContentEngineEffectResult::kLost; }),
      base::BindOnce(
          [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
          &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kPresentationFailed);
  EXPECT_FALSE(coordinator.state().FindViewport(Viewport(1))->displayed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusedRefreshFollowsHostActivation) {
  // Foreground tab activation (window.open, close-selects-neighbor): the
  // FOCUSED viewport's refresh adopts the host's active tab; an unfocused
  // viewport keeps its own displayed tab.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));

  // A new foreground tab appears in the host and takes model activation.
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(3);

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce(
        [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
        &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(3));

  coordinator.RefreshPresentation(Viewport(2), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       ExtensionActivationFailureCannotLeaveHostAheadOfPresentation) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  // The extension gateway enters SelectTab before touching host activation.
  // A failed native replacement returns an error receipt and leaves both the
  // displayed product fact and its host follower on the previous tab.
  presentation.fail_next = true;
  const std::optional<TabSelectionOutcome> outcome =
      coordinator.TrySelectTabSynchronously(Viewport(1), Target(2));

  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusChangeActivatesDisplayedTab) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  coordinator.SetFocusedViewport(Viewport(2));
  ASSERT_FALSE(hosts.activated.empty());
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(2)}));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(2));

  coordinator.SetFocusedViewport(Viewport(1));
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(1)}));
  ExpectValid();
}

// Chromium puts a tab in front of an Incognito window's own strip and
// activates the window before the refresh it caused has run.
TEST_F(WorkspaceCoordinatorTest, FocusKeepsTheTabJustOpenedInASealedViewport) {
  std::optional<Status> status;
  const auto record = [&] {
    status.reset();
    return base::BindOnce(
        [](std::optional<Status> *out, Status value) { *out = value; },
        &status);
  };
  coordinator.RegisterViewport(Viewport(1), record(),
                               /*sealed_ephemeral=*/true);
  ASSERT_EQ(status, Status::kOk);
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.OpenEphemeralViewport(Viewport(1), Space(1), Profile(1),
                                    HostHandle(1), Tab(1), record());
  ASSERT_EQ(status, Status::kOk);
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(2);
  coordinator.SetFocusedViewport(Viewport(1));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(2));
  coordinator.RefreshPresentation(Viewport(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(2));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FocusActivationMovesAndExpectedDeactivationClearsProjection) {
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));

  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_TRUE(coordinator.state().FindViewport(Viewport(1))->focused);
  EXPECT_FALSE(coordinator.state().FindViewport(Viewport(2))->focused);

  coordinator.SetFocusedViewport(Viewport(2));
  EXPECT_FALSE(coordinator.state().FindViewport(Viewport(1))->focused);
  ASSERT_TRUE(coordinator.state().FindViewport(Viewport(2))->focused);

  std::optional<Status> status;
  coordinator.ClearFocusedViewport(
      Viewport(1), base::BindOnce([](std::optional<Status> *out,
                                     Status value) { *out = value; },
                                  &status));
  EXPECT_EQ(status, Status::kStaleRequest);
  EXPECT_TRUE(coordinator.state().FindViewport(Viewport(2))->focused);

  coordinator.ClearFocusedViewport(
      Viewport(2), base::BindOnce([](std::optional<Status> *out,
                                     Status value) { *out = value; },
                                  &status));
  EXPECT_EQ(status, Status::kOk);
  EXPECT_FALSE(coordinator.state().FindViewport(Viewport(1))->focused);
  EXPECT_FALSE(coordinator.state().FindViewport(Viewport(2))->focused);
  ASSERT_FALSE(projections.snapshots.empty());
  EXPECT_FALSE(std::ranges::any_of(
      projections.snapshots.back().viewports,
      [](const ViewportRecord &viewport) { return viewport.focused; }));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveSharedSpaceClearsEveryViewport) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));

  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1),
      base::BindOnce([](std::optional<Status> *out, Status s) { *out = s; },
                     &status));
  profile_loader.CompleteNext(true);
  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(1)});
  for (int viewport = 1; viewport <= 2; ++viewport) {
    const ViewportRecord *record =
        coordinator.state().FindViewport(Viewport(viewport));
    ASSERT_NE(record, nullptr);
    EXPECT_FALSE(record->committed_space_id.has_value());
    EXPECT_FALSE(record->displayed.has_value());
    EXPECT_EQ(presentation.attached[Viewport(viewport)], std::nullopt);
  }
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, MismatchedHostIsRetiredAndNeverAttached) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  std::optional<SelectionOutcome> outcome;
  coordinator.SelectSpace(
      Viewport(1), Space(1),
      base::BindOnce([](std::optional<SelectionOutcome> *out,
                        SelectionOutcome result) { *out = result; },
                     &outcome));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(PreparedHost{Space(2), Profile(1), HostHandle(91)});

  EXPECT_EQ(outcome, SelectionOutcome::kHostIdentityMismatch);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(91)});
  EXPECT_TRUE(presentation.calls.empty());
  EXPECT_FALSE(coordinator.state().CommittedSpace(Viewport(1)));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, EmptySpaceCommitsLandingWithoutHost) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);

  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ASSERT_EQ(presentation.calls.size(), 1u);
  EXPECT_FALSE(presentation.calls[0].target_host.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       HostlessSpaceMaterializesAndBindsOneCheckedHost) {
  Add(Space(1), Profile(1));
  ASSERT_FALSE(coordinator.state().FindSpace(Space(1))->host);
  std::optional<Status> outcome;

  coordinator.EnsureSpaceHost(Space(1),
                              base::BindOnce([](std::optional<Status> *out,
                                                Status value) { *out = value; },
                                             &outcome));

  ASSERT_EQ(profile_loader.requests.size(), 1u);
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(9)));

  EXPECT_EQ(outcome, Status::kOk);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(9));
  EXPECT_TRUE(hosts.retired.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, ReentrantProjectionSelectionRunsAfterCommit) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  bool requested_second = false;
  projections.on_publish = base::BindRepeating(
      [](WorkspaceCoordinator *coordinator, bool *requested_second) {
        const SpaceRecord *committed =
            coordinator->state().CommittedSpace(Viewport(1));
        if (!*requested_second && committed && committed->id == Space(1)) {
          *requested_second = true;
          coordinator->SelectSpace(Viewport(1), Space(2));
        }
      },
      base::Unretained(&coordinator), base::Unretained(&requested_second));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_TRUE(requested_second);
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(1));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->pending->token.target_space_id,
            Space(2));

  CompleteSelectionWithHost(HostHandle(2));
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RemoveSpaceRetiresHostAndClearsPresentation) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(5));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(5));

  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1),
      base::BindOnce([](std::optional<Status> *out, Status s) { *out = s; },
                     &status));
  profile_loader.CompleteNext(true);

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(5)});
  // The viewport's native presentation was released (Landing owns the
  // island), not left pointing at a retired host.
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_FALSE(
      coordinator.state().FindViewport(Viewport(1))->committed_space_id);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RemoveSpaceReplaceAndDetachFailureQuarantinesUntilCheckedRecovery) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(5)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(5)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(5));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(5));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(5));
  ASSERT_EQ(presentation.attached[Viewport(2)], HostHandle(5));

  presentation.fail_next = true;
  presentation.fail_detach = true;
  projections.snapshots.clear();
  std::optional<Status> status;
  coordinator.RemoveSpace(Space(1),
                          base::BindOnce([](std::optional<Status> *out,
                                            Status value) { *out = value; },
                                         &status));
  profile_loader.CompleteNext(true);

  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1)), nullptr);
  const ViewportRecord *degraded =
      coordinator.state().FindViewport(Viewport(1));
  ASSERT_NE(degraded, nullptr);
  EXPECT_FALSE(degraded->committed_space_id);
  EXPECT_FALSE(degraded->displayed);
  EXPECT_EQ(degraded->native_presentation_verification,
            NativePresentationVerification::kUnverified);
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(5));
  const ViewportRecord *verified =
      coordinator.state().FindViewport(Viewport(2));
  ASSERT_NE(verified, nullptr);
  EXPECT_FALSE(verified->committed_space_id);
  EXPECT_FALSE(verified->displayed);
  EXPECT_EQ(verified->native_presentation_verification,
            NativePresentationVerification::kVerified);
  EXPECT_EQ(presentation.attached[Viewport(2)], std::nullopt);
  EXPECT_TRUE(hosts.retired.empty());
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();

  std::optional<RefreshOutcome> refreshed;
  presentation.fail_detach = true;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome value) { *out = value; },
                                  &refreshed));
  EXPECT_EQ(refreshed, RefreshOutcome::kPresentationFailed);
  EXPECT_TRUE(hosts.retired.empty());
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->native_presentation_verification,
            NativePresentationVerification::kUnverified);

  refreshed.reset();
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome value) { *out = value; },
                                  &refreshed));
  EXPECT_EQ(refreshed, RefreshOutcome::kRefreshed);
  EXPECT_EQ(presentation.attached[Viewport(1)], std::nullopt);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(5)});
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->native_presentation_verification,
            NativePresentationVerification::kVerified);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RebindProfileRepresentsEveryAffectedViewportBeforeSuccess) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(6));
  ASSERT_EQ(presentation.attached[Viewport(2)], HostHandle(6));

  projections.snapshots.clear();
  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));

  EXPECT_FALSE(result.has_value());
  // The old profile loads first: the saved folder moves out of its
  // BookmarkModel. Then the target loads.
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(1));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(profile_loader.requests.size(), 1u);
  EXPECT_EQ(profile_loader.requests.front().profile_key, Profile(2));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  EXPECT_EQ(hosts.requests.front().profile_key, Profile(2));
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));

  ASSERT_TRUE(result.has_value());
  EXPECT_EQ(result->status, Status::kOk);
  EXPECT_EQ(result->outcome, RebindOutcome::kCommitted);
  EXPECT_TRUE(result->profile_binding_committed);
  EXPECT_EQ(result->affected_viewports,
            (std::vector<RebindViewportReceipt>{{Viewport(1), true, true},
                                                {Viewport(2), true, true}}));
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(6)});
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  EXPECT_EQ(presentation.attached[Viewport(2)], HostHandle(7));
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(2));
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(7));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->committed_space_id,
            Space(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->committed_space_id,
            Space(1));
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RebindProfileValidationRejectsBeforePresentationEffects) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  const size_t replace_calls = presentation.calls.size();

  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), ProfileKey(),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));

  ASSERT_TRUE(result.has_value());
  EXPECT_EQ(result->status, Status::kInvalidArgument);
  EXPECT_EQ(presentation.calls.size(), replace_calls);
  EXPECT_TRUE(hosts.retired.empty());
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(6));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->committed_space_id,
            Space(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RebindPausesOnlyAffectedSpaceAndViewportCommands) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));

  std::optional<Status> unrelated;
  coordinator.RenameSpace(Space(2), "Unblocked",
                          base::BindOnce([](std::optional<Status> *out,
                                            Status value) { *out = value; },
                                         &unrelated));
  EXPECT_EQ(unrelated, Status::kOk);
  EXPECT_EQ(coordinator.state().FindSpace(Space(2))->name, "Unblocked");

  std::optional<Status> affected;
  coordinator.RenameSpace(Space(1), "After rebind",
                          base::BindOnce([](std::optional<Status> *out,
                                            Status value) { *out = value; },
                                         &affected));
  EXPECT_FALSE(affected);

  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));
  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(affected, Status::kOk);
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->name, "After rebind");
  ExpectValid();
}

// An unfavorite issued from another same-profile space still demotes into the
// space of the viewport that displays the instance. While that space is
// rebinding, its old host is about to retire, so the command must wait for the
// rebind instead of demoting the tab into a doomed host.
TEST_F(WorkspaceCoordinatorTest, FavoriteDemotionWaitsForARebindItCouldTarget) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  ASSERT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(7)),
            coordinator.state().FindViewport(Viewport(1)));
  favorites.row_favorite = true;
  favorites.live_favorite = true;
  favorites.ResetCalls();

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));

  std::optional<FavoriteMutationOutcome> demoted;
  coordinator.SetFavorite(
      Saved(2), Tab(7), false,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &demoted));
  EXPECT_FALSE(demoted) << "a demotion ran into a space mid-rebind";
  EXPECT_TRUE(favorites.calls.empty());

  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));
  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_TRUE(demoted);
  ExpectValid();
}

// The synchronous tab-edit gateways ask this before touching a host. A rebind
// blocks the space it moves and every space of the profile it leaves; a space
// of another profile is unaffected.
TEST_F(WorkspaceCoordinatorTest, AHostEditIsRefusedWhileARebindCouldTargetIt) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  Add(Space(3), Profile(3));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  EXPECT_TRUE(coordinator.CanEditHostNow(Space(1), Profile(1)));

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));

  EXPECT_FALSE(coordinator.CanEditHostNow(Space(1), Profile(1)));
  EXPECT_FALSE(coordinator.CanEditHostNow(Space(2), Profile(1)))
      << "another space of the profile the rebind is leaving";
  EXPECT_FALSE(coordinator.CanEditHostNow(std::nullopt, Profile(1)))
      << "the favorites host of that profile";
  EXPECT_TRUE(coordinator.CanEditHostNow(Space(3), Profile(3)));

  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));
  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_TRUE(coordinator.CanEditHostNow(Space(1), Profile(2)));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FavoriteFolderDropWaitsForRebindAsOneAtomicPlacement) {
  Add(Space(1), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  favorites.row_favorite = true;
  favorites.live_favorite = true;
  favorites.ResetCalls();

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));

  std::optional<FavoriteMutationOutcome> dropped;
  coordinator.MoveFavoriteToFolder(
      Saved(1), Tab(1), SavedRowPlacement{"folder-7", "saved-9"},
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &dropped));
  EXPECT_FALSE(dropped);
  EXPECT_TRUE(favorites.calls.empty());

  // Environmental rebind failure keeps the old profile authority. The whole
  // drag intent then resumes: live demotion and exact folder/index durable
  // placement, never an unfavorite-only default-root commit.
  CompleteRebindProfileLoads(false);

  ASSERT_TRUE(rebound);
  EXPECT_NE(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(dropped, FavoriteMutationOutcome::kCommitted);
  EXPECT_FALSE(favorites.row_favorite);
  EXPECT_FALSE(favorites.live_favorite);
  // The placement reaches the durable commit as identities, resolved only
  // there: three rebind loads later, "index 3" would name another row.
  EXPECT_EQ(favorites.last_target_placement,
            std::make_optional(SavedRowPlacement{"folder-7", "saved-9"}));
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{"resolve", "prepare_space",
                                      "begin_suppression", "move_live_to_space",
                                      "move_row_to_space", "end_suppression"}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FavoriteFolderDropDeclinesWholeIntentAfterProfileAuthorityChanges) {
  Add(Space(1), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  favorites.row_favorite = true;
  favorites.live_favorite = true;
  favorites.ResetCalls();

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));
  std::optional<FavoriteMutationOutcome> dropped;
  coordinator.MoveFavoriteToFolder(
      Saved(1), Tab(1), SavedRowPlacement{"folder-7", "saved-9"},
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &dropped));
  ASSERT_FALSE(dropped);

  CompleteRebindProfileLoads(true);
  ASSERT_EQ(hosts.requests.size(), 1u);
  // The requested row/folder identities belonged to the retired profile.
  // Once the rebind commits, resolution in the new authority must reject the
  // entire intent before either the live host or BookmarkModel is changed.
  favorites.resolve_success = false;
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(2)));

  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(dropped, FavoriteMutationOutcome::kInvalidRequest);
  EXPECT_TRUE(favorites.row_favorite);
  EXPECT_TRUE(favorites.live_favorite);
  EXPECT_FALSE(favorites.last_target_placement);
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{"can_move_space_folder",
                                      "copy_space_folder",
                                      "remove_space_folder", "sync_saved"}))
      << "the captured SavedTarget must fail before consulting the rebound "
         "profile's saved authority";
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       ExternalSavedMoveWaitsForDestinationProfileRebind) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  coordinator.BindHost(Space(2), Profile(1), HostHandle(2));
  favorites.saved_live_space = Space(1);

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(2), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));
  ASSERT_EQ(profile_loader.requests.size(), 1u);

  std::optional<ExternalSavedRowMoveOutcome> moved;
  coordinator.ReconcileExternalSavedRowMove(
      Space(1), Space(2), Tab(1),
      base::BindOnce([](std::optional<ExternalSavedRowMoveOutcome> *out,
                        ExternalSavedRowMoveOutcome value) { *out = value; },
                     &moved));

  // The destination's old-profile host is pending retirement. The external
  // move must remain behind that destination-scoped barrier rather than
  // entering a host that the rebind is about to destroy.
  EXPECT_FALSE(moved.has_value());
  EXPECT_EQ(favorites.saved_live_space, Space(1));
  EXPECT_EQ(std::ranges::count(favorites.calls, "move_saved_space_live"), 0);

  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(3)));

  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(moved, ExternalSavedRowMoveOutcome::kInvalidRequest);
  EXPECT_EQ(favorites.saved_live_space, Space(1));
  EXPECT_EQ(std::ranges::count(favorites.calls, "move_saved_space_live"), 0);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(2)});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       ExternalFavoriteSubtreeRemovalWaitsForProfileRebind) {
  Add(Space(1), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  favorites.row_favorite = true;
  favorites.live_favorite = true;

  std::optional<RebindSpaceProfileResult> rebound;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &rebound));
  ASSERT_EQ(profile_loader.requests.size(), 1u);

  std::optional<OutsideFavoriteWriteOutcome> removed;
  coordinator.FollowOutsideFavoriteWrites(
      Profile(1), {OutsideFavoriteWrite{Tab(1), false, std::nullopt}},
      base::BindOnce([](std::optional<OutsideFavoriteWriteOutcome> *out,
                        OutsideFavoriteWriteOutcome value) { *out = value; },
                     &removed));

  // The only profile-1 target is the rebind's old host, which will be retired
  // if the profile-2 binding commits. The outside deletion must stay behind
  // that transaction instead of demoting the only live instance into the
  // doomed host.
  EXPECT_FALSE(removed.has_value());
  EXPECT_TRUE(favorites.live_favorite);
  EXPECT_EQ(std::ranges::count(favorites.calls, "move_live_to_space"), 0);

  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(2)));

  // Profile 1 now has no space to demote into. The row is still deleted, so the
  // instance is recovered forward to it (unloaded), never kept as a favorite
  // for a bookmark the bridge would have to resurrect.
  ASSERT_TRUE(rebound);
  EXPECT_EQ(rebound->outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(removed, OutsideFavoriteWriteOutcome::kRecoveredForward);
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_EQ(std::ranges::count(favorites.calls, "recover_live_to_durable"), 1);
  EXPECT_EQ(std::ranges::count(favorites.calls, "move_live_to_space"), 0);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(1)});
  ExpectValid();
}

// The bookmark row is the authority. When an outside writer removed it and the
// checked live move then fails, the instance converges on the row (recovered
// into the space), never back onto the deleted favorite by undo.
TEST_F(WorkspaceCoordinatorTest,
       AnOutsideRemovalWhoseLiveMoveFailsRecoversForwardNotByUndo) {
  Add(Space(1), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  favorites.row_favorite = false;
  favorites.live_favorite = true;
  favorites.live_move_success = false;

  std::optional<OutsideFavoriteWriteOutcome> removed;
  coordinator.FollowOutsideFavoriteWrites(
      Profile(1), {OutsideFavoriteWrite{Tab(1), false, std::nullopt}},
      base::BindOnce([](std::optional<OutsideFavoriteWriteOutcome> *out,
                        OutsideFavoriteWriteOutcome value) { *out = value; },
                     &removed));

  EXPECT_EQ(removed, OutsideFavoriteWriteOutcome::kRecoveredForward);
  EXPECT_EQ(std::ranges::count(favorites.calls, "move_live_to_space"), 1);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_live_move"), 0);
  EXPECT_EQ(std::ranges::count(favorites.calls, "recover_live_to_durable"), 1);
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_FALSE(favorites.suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, AnOutsideRemovalDemotesTheLiveInstance) {
  Add(Space(1), Profile(1));
  coordinator.BindHost(Space(1), Profile(1), HostHandle(1));
  favorites.row_favorite = false;
  favorites.live_favorite = true;

  std::optional<OutsideFavoriteWriteOutcome> removed;
  coordinator.FollowOutsideFavoriteWrites(
      Profile(1), {OutsideFavoriteWrite{Tab(1), false, std::nullopt}},
      base::BindOnce([](std::optional<OutsideFavoriteWriteOutcome> *out,
                        OutsideFavoriteWriteOutcome value) { *out = value; },
                     &removed));

  EXPECT_EQ(removed, OutsideFavoriteWriteOutcome::kFollowed);
  EXPECT_EQ(favorites.last_live_move_space, Space(1));
  EXPECT_FALSE(favorites.live_favorite);
  EXPECT_EQ(std::ranges::count(favorites.calls, "recover_live_to_durable"), 0);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FocuslessCreateCompletionPreservesLastFocusedStartupSpace) {
  const SpaceId first_space("11111111-1111-4111-8111-111111111111");
  const SpaceId last_focused_space("22222222-2222-4222-8222-222222222222");
  SpaceSeed create_seed = CreateSeed(3);
  create_seed.id = SpaceId("33333333-3333-4333-8333-333333333333");
  base::ScopedTempDir temp_dir;
  ASSERT_TRUE(temp_dir.CreateUniqueTempDir());
  const base::FilePath storage_path =
      temp_dir.GetPath().AppendASCII("TangentSpaces.json");
  std::unique_ptr<SpaceRegistry> registry =
      SpaceRegistry::CreateForTesting(storage_path, {});

  Add(first_space, Profile(1));
  Add(last_focused_space, Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(2)] = {Tab(2)};
  presentation.host_active[HostHandle(2)] = Tab(2);
  coordinator.SelectSpace(Viewport(1), last_focused_space);
  CompleteSelectionWithHost(HostHandle(2));
  coordinator.SetFocusedViewport(Viewport(1));
  std::string error;
  DurableCatalogSnapshot last_durable =
      ProjectDurableCatalogSnapshot(coordinator.state().Snapshot());
  ASSERT_TRUE(registry->PersistSnapshotNow(last_durable, &error)) << error;
  projections.persist_hook = base::BindRepeating(
      [](SpaceRegistry *registry, DurableCatalogSnapshot *last_durable,
         const WorkspaceSnapshot &snapshot) {
        std::string error;
        DurableCatalogSnapshot candidate = ProjectDurableCatalogSnapshot(
            snapshot, last_durable->contents.startup_active_space_id);
        if (!registry->PersistSnapshotNow(candidate, &error)) {
          return false;
        }
        *last_durable = std::move(candidate);
        return true;
      },
      registry.get(), &last_durable);

  std::optional<CreateSpaceOutcome> created;
  coordinator.CreateSpaceForViewport(
      Viewport(1), 91, std::move(create_seed),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &created));
  ASSERT_EQ(profile_loader.requests.size(), 1u);

  // Drive the real ordering: the checked catalog mutation remains pending on
  // profile load, then app deactivation clears focus before completion enters
  // SpaceRegistry::PersistSnapshotNow.
  coordinator.ClearFocusedViewport(Viewport(1));
  ASSERT_FALSE(coordinator.state().FindViewport(Viewport(1))->focused);
  profile_loader.CompleteNext(true);
  ASSERT_EQ(created, CreateSpaceOutcome::kCommitted);
  registry.reset();

  registry = SpaceRegistry::CreateForTesting(storage_path, {});
  const SpaceRegistry::LoadedCatalog loaded =
      registry->TakeLoadedCatalogForHydration();
  EXPECT_EQ(loaded.startup_active_space_id, last_focused_space.value());
  ExpectValid();
}

// A rebind moves the space. The fixture shared by the tests below: Space(1) on
// Profile(1), shown in Viewport(1), its host 6 holding two split tabs and its
// saved folder three nodes.
class WorkspaceCoordinatorRebindMoveTest : public WorkspaceCoordinatorTest {
protected:
  void SetUp() override {
    WorkspaceCoordinatorTest::SetUp();
    Add(Space(1), Profile(1));
    AddViewport(Viewport(1));
    presentation.host_tabs[HostHandle(6)] = {Tab(1), Tab(2)};
    presentation.host_splits[HostHandle(6)] = {
        {SplitIdOf(44), {Tab(1), Tab(2)}}};
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(6));
    favorites.space_folders[{Profile(1), Space(1)}] = 3;
    favorites.ResetCalls();
  }

  RebindSpaceProfileResult RebindToProfile2() {
    std::optional<RebindSpaceProfileResult> result;
    coordinator.RebindSpaceProfile(
        Space(1), Profile(2),
        base::BindOnce(
            [](std::optional<RebindSpaceProfileResult> *out,
               RebindSpaceProfileResult value) { *out = std::move(value); },
            &result));
    CompleteRebindProfileLoads(true);
    hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));
    CHECK(result.has_value());
    return std::move(*result);
  }

  void ExpectSpaceStayedOnProfile1() {
    EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key,
              Profile(1));
    EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(6));
    EXPECT_EQ(presentation.host_tabs[HostHandle(6)],
              (std::vector<TabId>{Tab(1), Tab(2)}));
    EXPECT_EQ(hosts.retired, std::vector{HostHandle(7)});
    EXPECT_EQ((favorites.space_folders[{Profile(1), Space(1)}]), 3u);
    EXPECT_FALSE((favorites.space_folders.contains({Profile(2), Space(1)})));
    EXPECT_EQ(std::ranges::count(favorites.calls, "remove_space_folder"), 0);
  }
};

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindCarriesEveryTabAndTheSavedFolder) {
  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.status, Status::kOk);
  EXPECT_EQ(result.outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(hosts.carries, (std::vector<std::pair<HostHandle, HostHandle>>{
                               {HostHandle(6), HostHandle(7)}}));
  EXPECT_EQ(presentation.host_tabs[HostHandle(7)],
            (std::vector<TabId>{Tab(1), Tab(2)}));
  ASSERT_EQ(presentation.host_splits[HostHandle(7)].size(), 1u);
  EXPECT_EQ(presentation.host_splits[HostHandle(7)][0].tabs,
            (std::vector<TabId>{Tab(1), Tab(2)}));
  EXPECT_EQ((favorites.space_folders[{Profile(2), Space(1)}]), 3u);
  EXPECT_FALSE((favorites.space_folders.contains({Profile(1), Space(1)})));
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(6)});
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(2));
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(7));
  // The viewport keeps showing the split it showed, now from the carried
  // host. Before, the rebind committed Landing over a host with tabs, so
  // every carry reported itself degraded.
  EXPECT_EQ(result.affected_viewports,
            (std::vector<RebindViewportReceipt>{{Viewport(1), false, true}}));
  EXPECT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  const ViewportRecord *viewport = coordinator.state().FindViewport(Viewport(1));
  ASSERT_TRUE(viewport->displayed);
  ASSERT_TRUE(std::holds_alternative<DisplayedSplit>(*viewport->displayed));
  EXPECT_EQ(std::get<DisplayedSplit>(*viewport->displayed).panes[0].tab_id,
            Tab(1));
  EXPECT_EQ(std::get<DisplayedSplit>(*viewport->displayed).panes[1].tab_id,
            Tab(2));
  ExpectValid();
}

// Two windows on one space each keep a tab of their own. A second window cannot
// take the tab the first one already took in the same rebind.
TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindPresentsEachWindowItsOwnCarriedTab) {
  presentation.host_splits[HostHandle(6)].clear();
  presentation.host_tabs[HostHandle(6)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(6)] = Tab(1);
  coordinator.RefreshPresentation(Viewport(1), {});
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))
                ->active_displayed_tab()->tab_id,
            Tab(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))
                ->active_displayed_tab()->tab_id,
            Tab(2));
  presentation.host_active[HostHandle(7)] = Tab(1);

  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.outcome, RebindOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))
                ->active_displayed_tab()->tab_id,
            Tab(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))
                ->active_displayed_tab()->tab_id,
            Tab(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindThatLosesATabKeepsTheSpaceOnItsOldProfile) {
  hosts.drop_carried_tab = true;

  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.status, Status::kHostPreparationFailed);
  EXPECT_FALSE(result.profile_binding_committed);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 1);
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindWithAShortFolderCopyUndoesItAndKeepsTheOldProfile) {
  favorites.truncate_folder_copy = true;

  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.status, Status::kPersistenceFailed);
  EXPECT_FALSE(result.profile_binding_committed);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 1);
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest, RetriesCopyOnSamePreparedHost) {
  favorites.disturbed = 2;
  EXPECT_TRUE(RebindToProfile2().profile_binding_committed);
  EXPECT_EQ(favorites.saves, 3);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 2);
  EXPECT_EQ(hosts.carries.size(), 1u);
  EXPECT_EQ((favorites.space_folders[{Profile(2), Space(1)}]), 3u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest, StopsAfterThreeDisturbedCopies) {
  favorites.disturbed = 3;
  EXPECT_FALSE(RebindToProfile2().profile_binding_committed);
  EXPECT_EQ(favorites.saves, 3);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 3);
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest, FailedBookmarkWriteRollsBack) {
  favorites.save_copy = false;
  const auto result = RebindToProfile2();
  EXPECT_EQ(result.status, Status::kPersistenceFailed);
  EXPECT_FALSE(result.profile_binding_committed);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 1);
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindWhoseCatalogWriteFailsUndoesBothCopies) {
  projections.persistence_success = false;

  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.status, Status::kPersistenceFailed);
  EXPECT_FALSE(result.profile_binding_committed);
  EXPECT_EQ(std::ranges::count(favorites.calls, "undo_space_folder_copy"), 1);
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindRefusedByTheFolderPreflightTouchesNothing) {
  favorites.space_folder_move_success = false;

  const RebindSpaceProfileResult result = RebindToProfile2();

  EXPECT_EQ(result.status, Status::kPersistenceFailed);
  EXPECT_TRUE(hosts.carries.empty());
  EXPECT_EQ(favorites.calls,
            (std::vector<std::string>{"can_move_space_folder"}));
  ExpectSpaceStayedOnProfile1();
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindFromAProfileThatFailsToLoadTouchesNothing) {
  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));
  ASSERT_EQ(profile_loader.requests.front().profile_key, Profile(1));
  profile_loader.CompleteNext(false);

  ASSERT_TRUE(result);
  EXPECT_EQ(result->status, Status::kProfileLoadFailed);
  EXPECT_TRUE(profile_loader.requests.empty());
  EXPECT_TRUE(hosts.requests.empty());
  EXPECT_TRUE(favorites.calls.empty());
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorRebindMoveTest,
       RebindFromAProfileGoneFromDiskMovesWithoutAFolder) {
  profile_loader.missing_profiles.insert(Profile(1));
  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));
  profile_loader.CompleteNext(false);
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));

  ASSERT_TRUE(result);
  EXPECT_EQ(result->outcome, RebindOutcome::kCommitted);
  EXPECT_TRUE(favorites.calls.empty())
      << "a profile gone from disk took its BookmarkModel with it";
  EXPECT_EQ(presentation.host_tabs[HostHandle(7)],
            (std::vector<TabId>{Tab(1), Tab(2)}));
  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->profile_key, Profile(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RebindPresentationFailureCommitsDefinedLandingRecoveryWithReceipts) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(6));

  presentation.fail_next = true;
  projections.snapshots.clear();
  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));
  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));

  ASSERT_TRUE(result.has_value());
  EXPECT_EQ(result->status, Status::kOk);
  EXPECT_EQ(result->outcome, RebindOutcome::kCommittedWithDegradation);
  EXPECT_TRUE(result->profile_binding_committed);
  EXPECT_EQ(result->affected_viewports,
            (std::vector<RebindViewportReceipt>{{Viewport(1), true, true},
                                                {Viewport(2), true, true}}));
  for (const ViewportId &viewport : {Viewport(1), Viewport(2)}) {
    const ViewportRecord *record = coordinator.state().FindViewport(viewport);
    ASSERT_NE(record, nullptr);
    EXPECT_EQ(record->committed_space_id, Space(1));
    EXPECT_FALSE(record->displayed);
    EXPECT_EQ(presentation.attached[viewport], std::nullopt);
  }
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       RebindUnverifiedDetachQuarantinesOldHostUntilCheckedRecovery) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(6));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(6));

  presentation.fail_next = true;
  presentation.fail_detach = true;
  std::optional<RebindSpaceProfileResult> result;
  coordinator.RebindSpaceProfile(
      Space(1), Profile(2),
      base::BindOnce(
          [](std::optional<RebindSpaceProfileResult> *out,
             RebindSpaceProfileResult value) { *out = std::move(value); },
          &result));
  CompleteRebindProfileLoads(true);
  hosts.CompleteNext(hosts.MatchingHost(HostHandle(7)));

  ASSERT_TRUE(result);
  EXPECT_EQ(result->status, Status::kOk);
  EXPECT_EQ(result->outcome, RebindOutcome::kCommittedWithDegradation);
  EXPECT_TRUE(result->profile_binding_committed);
  EXPECT_EQ(result->affected_viewports,
            (std::vector<RebindViewportReceipt>{{Viewport(1), true, false},
                                                {Viewport(2), true, true}}));
  EXPECT_TRUE(hosts.retired.empty());
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->native_presentation_verification,
            NativePresentationVerification::kUnverified);

  std::optional<RefreshOutcome> refreshed;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome value) { *out = value; },
                                  &refreshed));
  EXPECT_EQ(refreshed, RefreshOutcome::kRefreshed);
  EXPECT_EQ(hosts.retired, std::vector{HostHandle(6)});
  EXPECT_EQ(coordinator.state()
                .FindViewport(Viewport(1))
                ->native_presentation_verification,
            NativePresentationVerification::kVerified);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshReattachesCommittedHostWithoutFocus) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(7));
  ASSERT_EQ(presentation.attached[Viewport(1)], HostHandle(7));
  const size_t replaces_before = presentation.calls.size();
  const size_t focuses_before = presentation.focused.size();
  const uint64_t revision_before = coordinator.state().revision();

  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));

  ASSERT_EQ(outcome, RefreshOutcome::kRefreshed);
  ASSERT_EQ(presentation.calls.size(), replaces_before + 1);
  EXPECT_EQ(presentation.calls.back().old_host, HostHandle(7));
  EXPECT_EQ(presentation.calls.back().target_host, HostHandle(7));
  // Refresh must never steal focus or change logical state.
  EXPECT_EQ(presentation.focused.size(), focuses_before);
  EXPECT_EQ(coordinator.state().revision(), revision_before);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabAndClaimTransferFocusWinningViewport) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(7)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(7)] = Tab(1);
  presentation.host_tabs[HostHandle(8)] = {Tab(5)};
  presentation.host_active[HostHandle(8)] = Tab(5);
  presentation.favorites_tabs[Profile(1)] = {Tab(91), Tab(92)};

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(7));
  coordinator.SelectSpace(Viewport(2), Space(2));
  CompleteSelectionWithHost(HostHandle(8));

  presentation.focused.clear();
  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), TabTarget{Profile(1), Tab(91)},
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome o) { *out = o; },
                     &outcome));
  ASSERT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.focused, std::vector{Viewport(1)});

  // Switching to another favorite and back focuses the selecting viewport each
  // time without touching the other viewport.
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(92)});
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(91)});
  EXPECT_EQ(presentation.focused,
            (std::vector{Viewport(1), Viewport(1), Viewport(1)}));

  // Claim transfer focuses only the winning viewport, never the loser.
  presentation.focused.clear();
  std::optional<TabSelectionOutcome> transfer_outcome;
  coordinator.SelectTab(
      Viewport(2), TabTarget{Profile(1), Tab(91)},
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome o) { *out = o; },
                     &transfer_outcome));
  ASSERT_EQ(transfer_outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.focused, std::vector{Viewport(2)});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RefreshSkipsWhilePendingAndFailsClosed) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce(
        [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
        &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kNoCommittedSpace);

  coordinator.RefreshPresentation(Viewport(2), record());
  EXPECT_EQ(outcome, RefreshOutcome::kInvalidRequest);

  coordinator.SelectSpace(Viewport(1), Space(1));
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kSkippedPendingSelection);
  CompleteSelectionWithHost(HostHandle(3));

  presentation.fail_next = true;
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kPresentationFailed);
  // A failed refresh changes nothing: the committed space stays committed.
  EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteActivatesFavoritesHostNotSpaceHost) {
  // Favorites-host active-follows-focus: the focused viewport's displayed
  // favorite activates in its OWNING host — the profile's favorites host,
  // through the handle-free ActivateFavorite seam — while NO space host's
  // active tab ever moves.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  const size_t space_activations_before = hosts.activated.size();
  const size_t favorite_activations_before = hosts.favorite_activated.size();

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Target(7),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  // The favorite activated in the favorites host (activation-event-scoped
  // alignment)...
  ASSERT_EQ(hosts.favorite_activated.size(), favorite_activations_before + 1);
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(1), Tab(7)}));
  // ...and NO space host activation happened: its active tab is untouched.
  EXPECT_EQ(hosts.activated.size(), space_activations_before);
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));

  // A focus (re-)assertion re-activates the displayed favorite in the
  // favorites host — active follows focus — and still never touches a
  // space host.
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(hosts.favorite_activated.size(), favorite_activations_before + 2);
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(1), Tab(7)}));
  EXPECT_EQ(hosts.activated.size(), space_activations_before);
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, BackgroundSpaceCannotActivateSharedFavorite) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.favorites_tabs[Profile(1)] = {Tab(7), Tab(8)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  coordinator.SetFocusedViewport(Viewport(2));
  coordinator.SelectTab(Viewport(2), Target(8));
  coordinator.SetFocusedViewport(Viewport(1));
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(DisplayedIn(Viewport(1)), FavoriteDisplay(7));
  ASSERT_EQ(DisplayedIn(Viewport(2)), FavoriteDisplay(8));
  ASSERT_FALSE(hosts.favorite_activated.empty());
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(1), Tab(7)}));

  // Window 2 is its space's only viewport, but the favorites host is
  // shared with the focused window in space 1.
  const size_t before = hosts.favorite_activated.size();
  coordinator.RefreshPresentation(Viewport(2));
  EXPECT_EQ(DisplayedIn(Viewport(2)), FavoriteDisplay(8));
  EXPECT_EQ(hosts.favorite_activated.size(), before);
  coordinator.SetFocusedViewport(Viewport(2));
  EXPECT_EQ(hosts.favorite_activated.back(),
            (std::pair<ViewportId, TabId>{Viewport(2), Tab(8)}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteSelectableOnHostlessSpace) {
  // An empty (hostless) committed space can still display a favorite: the
  // instance lives in the profile's favorites host.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  ASSERT_EQ(coordinator.state().CommittedSpace(Viewport(1))->id, Space(1));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Target(7),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  const FakePresentationBackend::ReplaceCall &call = presentation.calls.back();
  EXPECT_EQ(call.profile_key, Profile(1));
  EXPECT_FALSE(call.target_host.has_value());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, PerSpaceMemoryWinsOverHostActiveOnReturn) {
  // Returning to a space shows what the user last viewed THERE (per-window
  // per-space memory) — consulted BEFORE the host-active fallback.
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  // The user selects the non-active tab, then leaves and returns.
  coordinator.SelectTab(Viewport(1), Target(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(2));
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(5));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  // Memory (Tab(2)) beats the host's active tab (Tab(1)).
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(2));

  // A vanished remembered tab is re-validated by the backend and falls back.
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteDisplayIsRememberedPerSpace) {
  // One favorite instance viewed from two same-profile spaces. Activating it
  // from either space attaches the SAME instance, never touches a SPACE host's
  // active tab (the focused display activates in the favorites host instead),
  // and each space's memory restores independently.
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SetFocusedViewport(Viewport(1));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // Space 2: its own host-active display first, then the same favorite.
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(5));
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // Neither space host's active tab moved at any point.
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  EXPECT_EQ(presentation.host_active[HostHandle(2)], Tab(5));

  // Returning to space 1 restores ITS memory — the favorite.
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FocusedRefreshKeepsDisplayedFavorite) {
  // Routine refreshes (strip churn, transplant reassert) must not kick a
  // focused viewport off its favorite onto the space host's stale active
  // tab; the favorite is preferred and re-validated instead. Only once the
  // instance is gone does the refresh fall back to the space host.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  std::optional<RefreshOutcome> outcome;
  auto record = [&outcome] {
    return base::BindOnce(
        [](std::optional<RefreshOutcome> *out, RefreshOutcome o) { *out = o; },
        &outcome);
  };
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  // The favorite instance unloads: the refresh falls back to the space
  // host's active tab and records it.
  presentation.favorites_tabs[Profile(1)] = {};
  coordinator.RefreshPresentation(Viewport(1), record());
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

// A space tab displayed by a viewport in another space sits in that space's
// host, which this viewport cannot present from. The transfer is refused before
// any effect.
TEST_F(WorkspaceCoordinatorTest, SpaceTabOfAnotherSpaceIsNotTakenAcrossSpaces) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  const size_t detaches_before = presentation.detach_calls.size();
  const uint64_t revision_before = coordinator.state().revision();

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(1),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(presentation.detach_calls.size(), detaches_before);
  EXPECT_EQ(coordinator.state().revision(), revision_before);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(5));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, FavoriteClaimTransfersAcrossViewports) {
  // Two windows on same-profile spaces: the shared favorite instance can be
  // displayed by only one of them (a native contents view has one parent).
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(7),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  ExpectRemoteActive(Viewport(1), RemoteDisplay(7, /*favorite=*/true));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            FavoriteDisplay(7));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(7))->id,
            Viewport(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabInsideSplitDisplaysWholeSplit) {
  // Selecting a tab that IsSplit in the host model displays the SPLIT — both
  // panes in host visual order, the selected tab as active pane — and the
  // commit claims BOTH panes.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(9), {Tab(2), Tab(3)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Target(3),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(9, 2, 3, /*active_pane=*/1));
  // BOTH panes are claimed by this viewport (display exclusivity spans every
  // pane Chromium considers visible together).
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(2))->id,
            Viewport(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(3))->id,
            Viewport(1));
  // Memory records the ACTIVE pane (the split fact re-resolves from the host
  // model on return).
  const DisplayedTab *remembered =
      coordinator.state().LastDisplayedForSpace(Viewport(1), Space(1));
  ASSERT_NE(remembered, nullptr);
  EXPECT_EQ(remembered->tab_id, Tab(3));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitCreatedWhileDisplayedResolvesOnRefresh) {
  // A split formed around the displayed tab (HandleSplitCreate -> host
  // mutation -> deferred reconcile -> RefreshPresentation) resolves into the
  // Split presentation with the displayed tab as active pane.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));

  // The host model gains the split fact; the presentation refresh projects
  // it.
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       SplitCreateAndCloseAreCoordinatorTransactions) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  projections.snapshots.clear();

  std::optional<TabSelectionOutcome> created;
  coordinator.CreateSplit(
      Viewport(1), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome value) { *out = value; },
                     &created));
  EXPECT_EQ(created, TabSelectionOutcome::kSelected);
  ASSERT_TRUE(std::holds_alternative<DisplayedSplit>(
      *coordinator.state().FindViewport(Viewport(1))->displayed));
  ASSERT_EQ(projections.snapshots.size(), 1u);

  projections.snapshots.clear();
  std::optional<TabSelectionOutcome> closed;
  coordinator.CloseSplit(
      Viewport(1), Target(1),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome value) { *out = value; },
                     &closed));
  EXPECT_EQ(closed, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  ASSERT_EQ(projections.snapshots.size(), 1u);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest,
       FailedSplitRollsBackUnderOneModelMutationBarrier) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  presentation.fail_next = true;
  projections.snapshots.clear();

  std::optional<TabSelectionOutcome> outcome;
  coordinator.CreateSplit(
      Viewport(1), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome value) { *out = value; },
                     &outcome));

  EXPECT_EQ(outcome, TabSelectionOutcome::kPresentationFailed);
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  EXPECT_EQ(presentation.suppression_begin_count, 1);
  EXPECT_EQ(presentation.suppression_end_count, 1);
  EXPECT_FALSE(presentation.model_mutation_suppressed);
  EXPECT_TRUE(projections.snapshots.empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitDissolveRefreshCollapsesToSingle) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));

  // The host split dissolves (RemoveSplit keeps both tabs); the refresh
  // resolves back to Single{the active pane's tab} and releases the other
  // pane's claim.
  presentation.host_splits[HostHandle(1)].clear();
  std::optional<RefreshOutcome> outcome;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome o) { *out = o; },
                                  &outcome));
  EXPECT_EQ(outcome, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(2)),
            nullptr);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectTabOnOtherPaneFlipsActivePane) {
  // Selecting the OTHER pane's tab of the displayed split is a pure
  // active-pane flip: same split value, moved active_pane, host activation
  // follows the new active pane when the viewport is focused.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(1), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/1));
  // Host activation followed the flip (the focused viewport's active pane).
  EXPECT_EQ(hosts.activated.back(),
            (std::pair<HostHandle, TabId>{HostHandle(1), Tab(2)}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitCreateRejectsPaneClaimedElsewhere) {
  // No silent steal and no fallback-to-single: split creation validates both
  // panes' claims before touching the host model.
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.CreateSplit(
      Viewport(1), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome value) { *out = value; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kClaimedByOtherViewport);
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(2))->id,
            Viewport(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SelectingClaimedSplitPaneTransfersWholeSplit) {
  // Selecting either pane transfers the whole displayed split as one claim
  // unit. The loser overlay is derived from the loser's own untouched memory,
  // so it names the pane the loser had active (either pane brings the whole
  // split back).
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(3));

  std::optional<TabSelectionOutcome> outcome;
  coordinator.SelectTab(
      Viewport(2), Target(2),
      base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                        TabSelectionOutcome result) { *out = result; },
                     &outcome));
  EXPECT_EQ(outcome, TabSelectionOutcome::kSelected);
  ExpectRemoteActive(Viewport(1), RemoteDisplay(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/1));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(2));
  EXPECT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(2))->id,
            Viewport(2));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, RememberedPaneReconstitutesSplitOnReturn) {
  // Memory stores only the ACTIVE pane, and that suffices: the split fact
  // lives in the host model, so returning to the space re-resolves the whole
  // split from the remembered pane tab.
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  presentation.host_tabs[HostHandle(2)] = {Tab(5)};
  presentation.host_active[HostHandle(2)] = Tab(5);

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));

  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(5));

  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SplitDisplay(4, 1, 2, /*active_pane=*/0));
  ExpectValid();
}

// "Active in another window" is derived from the claim it describes, so it
// cannot outlive it.
TEST_F(WorkspaceCoordinatorTest,
       ClaimantLeavingByCreateSpaceLeavesLoserRefreshable) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(2), Target(1));
  ASSERT_EQ(coordinator.state().DisplayingViewport(Profile(1), Tab(1))->id,
            Viewport(2));

  std::optional<CreateSpaceOutcome> created;
  coordinator.CreateSpaceForViewport(
      Viewport(2), 1, CreateSeed(2),
      base::BindOnce([](std::optional<CreateSpaceOutcome> *out,
                        CreateSpaceOutcome value) { *out = value; },
                     &created));
  profile_loader.CompleteNext(true);
  ASSERT_EQ(created, CreateSpaceOutcome::kCommitted);
  ExpectValid();

  std::optional<RefreshOutcome> refreshed;
  coordinator.RefreshPresentation(
      Viewport(1), base::BindOnce([](std::optional<RefreshOutcome> *out,
                                     RefreshOutcome o) { *out = o; },
                                  &refreshed));
  EXPECT_EQ(refreshed, RefreshOutcome::kRefreshed);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, OnlyForegroundFavoriteOpenSelectsInsertedTab) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  coordinator.SetFocusedViewport(Viewport(1));
  coordinator.SelectTab(Viewport(1), Target(7));
  coordinator.OpenFavoriteFallthroughTab(
      Viewport(1), GURL("https://example.com/background"), false);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            FavoriteDisplay(7));
  coordinator.OpenFavoriteFallthroughTab(
      Viewport(1), GURL("https://example.com/foreground"), true);
  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(501));
  ExpectValid();
}

// The prepared host must be bound: an unbound host is invisible to every later
// reducer, so each fallthrough would mint another one.
TEST_F(WorkspaceCoordinatorTest, FallthroughBindsTheSpaceHostItPrepares) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  profile_loader.CompleteNext(true);
  hosts.CompleteNext(std::nullopt);
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_FALSE(coordinator.state().FindSpace(Space(1))->host);
  favorites.ResetCalls();

  coordinator.OpenFavoriteFallthroughTab(
      Viewport(1), GURL("https://example.com/a"), /*foreground=*/true);
  coordinator.OpenFavoriteFallthroughTab(
      Viewport(1), GURL("https://example.com/b"), /*foreground=*/true);

  EXPECT_EQ(coordinator.state().FindSpace(Space(1))->host, HostHandle(1));
  EXPECT_EQ(std::ranges::count(favorites.calls, "prepare_space"), 1);
  EXPECT_EQ(peek.opened_in_space_host,
            (std::vector<HostHandle>{HostHandle(1), HostHandle(1)}));
  EXPECT_TRUE(hosts.retired.empty());
  ExpectValid();
}

// Fixture: S1 (host 5) shown by viewport 1, viewport 2 committed to hostless S2
// and displaying favorite tab 1.
class WorkspaceFavoriteDemotionPolicyTest : public WorkspaceCoordinatorTest {
protected:
  void SetUp() override {
    Add(Space(1), Profile(1));
    Add(Space(2), Profile(1));
    AddViewport(Viewport(1));
    AddViewport(Viewport(2));
    presentation.host_tabs[HostHandle(5)] = {Tab(2)};
    presentation.host_active[HostHandle(5)] = Tab(2);
    presentation.favorites_tabs[Profile(1)] = {Tab(1)};
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(5));
    coordinator.SelectSpace(Viewport(2), Space(2));
    profile_loader.CompleteNext(true);
    hosts.CompleteNext(std::nullopt);
    coordinator.SelectTab(Viewport(2), Target(1));
    ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
              FavoriteDisplay(1));
    favorites.row_favorite = true;
    favorites.live_favorite = true;
    favorites.prepared_hosts[Space(1)] = HostHandle(5);
    favorites.prepared_hosts[Space(2)] = HostHandle(9);
    favorites.ResetCalls();
  }

  void ExpectDemotedIntoClaimantSpace() {
    EXPECT_EQ(favorites.last_live_move_space, Space(2));
    EXPECT_EQ(coordinator.state().FindSpace(Space(2))->host, HostHandle(9));
    EXPECT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
              SpaceDisplay(1));
    EXPECT_EQ(coordinator.state().CommittedSpace(Viewport(2))->id, Space(2));
    ExpectValid();
  }
};

TEST_F(WorkspaceFavoriteDemotionPolicyTest, UnfavoriteDemotesIntoTheClaimantsSpace) {
  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.SetFavorite(
      Saved(1), Tab(1), /*favorite=*/false,
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));
  ASSERT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_EQ(favorites.last_row_space, Space(2));
  ExpectDemotedIntoClaimantSpace();
}

TEST_F(WorkspaceFavoriteDemotionPolicyTest, RemoveRowDemotesIntoTheClaimantsSpace) {
  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.RemoveSavedRow(
      Saved(1), Tab(1),
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));
  ASSERT_EQ(outcome, FavoriteMutationOutcome::kCommitted);
  EXPECT_TRUE(favorites.row_removed);
  ExpectDemotedIntoClaimantSpace();
}

// An explicit folder names S1, but the instance is on screen in S2. One
// atomic effect cannot honour both, so the request is refused before any
// effect rather than splitting the row from its live tab (rule 17).
TEST_F(WorkspaceFavoriteDemotionPolicyTest,
       MoveToFolderOfAnotherSpaceThanTheClaimantIsRefused) {
  const WorkspaceSnapshot before = coordinator.state().Snapshot();
  std::optional<FavoriteMutationOutcome> outcome;
  coordinator.MoveFavoriteToFolder(
      Saved(1), Tab(1), SavedRowPlacement{"folder-1", std::nullopt},
      base::BindOnce([](std::optional<FavoriteMutationOutcome> *out,
                        FavoriteMutationOutcome value) { *out = value; },
                     &outcome));
  EXPECT_EQ(outcome, FavoriteMutationOutcome::kInvalidRequest);
  EXPECT_FALSE(std::ranges::contains(favorites.calls, "move_live_to_space"));
  EXPECT_FALSE(std::ranges::contains(favorites.calls, "move_row_to_space"));
  EXPECT_EQ(coordinator.state().Snapshot(), before);
  ExpectValid();
}

// A focused refresh that falls back to another tab must make the host model
// agree, or stock commands keep targeting the closed neighbour Chromium picked.
TEST_F(WorkspaceCoordinatorTest, FocusedRefreshFallbackActivatesTheNewTab) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  AddViewport(Viewport(2));
  presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SetFocusedViewport(Viewport(1));
  ASSERT_EQ(coordinator.state().FindViewport(Viewport(2))->displayed,
            SpaceDisplay(2));

  // Tab 1 closes; Chromium activates its neighbour, which viewport 2 shows.
  presentation.host_tabs[HostHandle(1)] = {Tab(2), Tab(3)};
  presentation.host_active[HostHandle(1)] = Tab(2);
  hosts.activated.clear();
  coordinator.RefreshPresentation(Viewport(1));

  EXPECT_EQ(coordinator.state().FindViewport(Viewport(1))->displayed,
            SpaceDisplay(3));
  EXPECT_EQ(hosts.activated,
            (std::vector<std::pair<HostHandle, TabId>>{{HostHandle(1),
                                                        Tab(3)}}));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(3));
  ExpectValid();
}

// An empty durable catalog loads as "not first run", so every window would
// start with no space and no way back but space creation.
TEST_F(WorkspaceCoordinatorTest, TheLastDurableSpaceCannotBeRemoved) {
  Add(Space(1), Profile(1));
  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(1),
      base::BindOnce([](std::optional<Status> *out, Status s) { *out = s; },
                     &status));
  while (!profile_loader.requests.empty()) {
    profile_loader.CompleteNext(true);
  }
  EXPECT_EQ(status, Status::kInvalidArgument);
  EXPECT_NE(coordinator.state().FindSpace(Space(1)), nullptr);
  EXPECT_TRUE(favorites.removed_space_folders.empty());
  ExpectValid();
}

// A deleted space's saved rows must not persist and sync forever in a folder no
// UI can reach.
TEST_F(WorkspaceCoordinatorTest, RemovingASpaceRemovesItsSavedFolder) {
  Add(Space(1), Profile(1));
  Add(Space(2), Profile(1));
  std::optional<Status> status;
  coordinator.RemoveSpace(
      Space(2),
      base::BindOnce([](std::optional<Status> *out, Status s) { *out = s; },
                     &status));
  while (!profile_loader.requests.empty()) {
    profile_loader.CompleteNext(true);
  }
  EXPECT_EQ(status, Status::kOk);
  EXPECT_EQ(coordinator.state().FindSpace(Space(2)), nullptr);
  EXPECT_EQ(favorites.removed_space_folders, std::vector{Space(2)});
  ExpectValid();
}


// Split View transactions: each one is checked for its receipt and for its
// failure path, which must leave the previous presentation and the host split
// exactly as they were.
TEST_F(WorkspaceCoordinatorTest, SplitCreateWithSideLeftPutsTheJoiningTabInPaneZero) {
  ShowFirstOfThreeTabs();
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.CreateSplit(Viewport(1), Target(2), std::move(done),
                                      SplitSide::kLeft);
            }),
            TabSelectionOutcome::kSelected);
  // The anchor (Tab 1) stays the active pane, now on the right.
  EXPECT_EQ(DisplayedIn(Viewport(1)), SplitDisplay(101, 2, 1, /*active_pane=*/1));
  ASSERT_EQ(presentation.host_splits[HostHandle(1)].size(), 1u);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].tabs,
            (std::vector{Tab(2), Tab(1)}));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitCreateWithSideRightPutsTheJoiningTabInPaneOne) {
  ShowFirstOfThreeTabs();
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.CreateSplit(Viewport(1), Target(3), std::move(done),
                                      SplitSide::kRight);
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(DisplayedIn(Viewport(1)), SplitDisplay(101, 1, 3, /*active_pane=*/0));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedCreateWithSideLeavesTheSingleTab) {
  ShowFirstOfThreeTabs();
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.CreateSplit(Viewport(1), Target(2), std::move(done),
                                      SplitSide::kLeft);
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)), SpaceDisplay(1));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitSetRatioCommitsToTheHostSplitAndKeepsThePresentation) {
  ShowFirstOfThreeTabs();
  const DisplayedSplit split = FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitRatio(Viewport(1), Target(2), 0.3,
                                        std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.3);
  EXPECT_EQ(DisplayedIn(Viewport(1)), std::make_optional<DisplayedPresentation>(split));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedOrMalformedRatioLeavesTheOldRatio) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitRatio(Viewport(1), Target(1), 0.7,
                                        std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.5);
  for (const double bad : {0.0, 1.0, -0.2, std::nan("")}) {
    EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
                coordinator.SetSplitRatio(Viewport(1), Target(1), bad,
                                          std::move(done));
              }),
              TabSelectionOutcome::kInvalidRequest);
  }
  // A tab that is not a pane of the shown split is refused.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitRatio(Viewport(1), Target(3), 0.4,
                                        std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.5);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitSwapExchangesThePanesAndSizesFollowTheTabs) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  coordinator.SetSplitRatio(Viewport(1), Target(1), 0.3);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SwapSplit(Viewport(1), Target(1), std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  // Tab 1 stays active and moves to pane 1; it keeps its 30% share.
  EXPECT_EQ(DisplayedIn(Viewport(1)), SplitDisplay(101, 2, 1, /*active_pane=*/1));
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].tabs,
            (std::vector{Tab(2), Tab(1)}));
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.7);
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedSwapLeavesTheOrderAndTheRecord) {
  ShowFirstOfThreeTabs();
  const DisplayedSplit split = FormSplitWith(2);
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SwapSplit(Viewport(1), Target(2), std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)), std::make_optional<DisplayedPresentation>(split));
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].tabs,
            (std::vector{Tab(1), Tab(2)}));
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.5);
  // A single tab has no split to swap.
  coordinator.CloseSplit(Viewport(1), Target(1));
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SwapSplit(Viewport(1), Target(1), std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitOpenUrlInSplitOpensTheTrailingPaneActive) {
  ShowFirstOfThreeTabs();
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlInSplit(Viewport(1), Target(1),
                                         "https://example.com/",
                                         SplitSide::kRight, std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.opened_urls,
            std::vector<std::string>{"https://example.com/"});
  // The new tab (Tab 501) sits right of the anchor and is the active pane.
  EXPECT_EQ(DisplayedIn(Viewport(1)), SplitDisplay(101, 1, 501, /*active_pane=*/1));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(501), Tab(2), Tab(3)}));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedOpenUrlInSplitClosesNothingItDidNotOpen) {
  ShowFirstOfThreeTabs();
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlInSplit(Viewport(1), Target(1),
                                         "https://example.com/",
                                         SplitSide::kLeft, std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)), SpaceDisplay(1));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  // A stale anchor (not the shown tab), an empty URL, or a split already
  // shown is refused before any tab opens.
  for (auto request : {std::pair{2, std::string("https://a.test/")},
                       std::pair{1, std::string()}}) {
    EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
                coordinator.OpenUrlInSplit(Viewport(1), Target(request.first),
                                           request.second, SplitSide::kRight,
                                           std::move(done));
              }),
              TabSelectionOutcome::kInvalidRequest);
  }
  FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlInSplit(Viewport(1), Target(1),
                                         "https://a.test/", SplitSide::kRight,
                                         std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(presentation.opened_urls.size(), 1u);
  EXPECT_EQ(presentation.undo_open_calls, 0);
  ExpectValid();
}

// Split View layouts and panes.

TEST_F(WorkspaceCoordinatorTest, SplitSetLayoutCommitsTheHostModelLayout) {
  ShowFirstOfThreeTabs();
  const DisplayedSplit split = FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitLayout(Viewport(1), Target(2),
                                         SplitLayout::kStacked,
                                         std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].layout,
            SplitLayout::kStacked);
  // The presentation identity is unchanged: nothing about the layout is
  // WorkspaceState's.
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            std::make_optional<DisplayedPresentation>(split));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedOrMisaimedLayoutLeavesTheOldLayout) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitLayout(Viewport(1), Target(1),
                                         SplitLayout::kStacked,
                                         std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].layout,
            SplitLayout::kSideBySide);
  // Tab 3 is not a pane of the shown split.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitLayout(Viewport(1), Target(3),
                                         SplitLayout::kStacked,
                                         std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  // A single tab has no layout to set.
  coordinator.CloseSplit(Viewport(1), Target(1));
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.SetSplitLayout(Viewport(1), Target(1),
                                         SplitLayout::kStacked,
                                         std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitReplacePaneKeepsTheReplacedTabOpen) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.ReplaceSplitPane(Viewport(1), Target(2), Target(3),
                                           /*replacement_active=*/true,
                                           std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  // Same split id; tab 3 takes pane 1 and is active; tab 2 takes tab 3's
  // old index and stays open.
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            SplitDisplay(101, 1, 3, /*active_pane=*/1));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(3), Tab(2)}));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitReplacePaneKeepsTheOtherPaneActiveOnRequest) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.ReplaceSplitPane(Viewport(1), Target(2), Target(3),
                                           /*replacement_active=*/false,
                                           std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            SplitDisplay(101, 1, 3, /*active_pane=*/0));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedOrInvalidReplaceRestoresTheOldPair) {
  ShowFirstOfThreeTabs();
  const DisplayedSplit split = FormSplitWith(2);
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.ReplaceSplitPane(Viewport(1), Target(2), Target(3),
                                           /*replacement_active=*/true,
                                           std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            std::make_optional<DisplayedPresentation>(split));
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].tabs,
            (std::vector{Tab(1), Tab(2)}));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  // A pane cannot replace its own split's pane, and another profile's tab
  // is never a candidate.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.ReplaceSplitPane(Viewport(1), Target(2), Target(1),
                                           /*replacement_active=*/true,
                                           std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.ReplaceSplitPane(
                  Viewport(1), Target(2), TabTarget{Profile(2), Tab(3)},
                  /*replacement_active=*/true, std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(presentation.replace_pane_calls, 1);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitLinkToSplitReplacesTheOtherPaneOnly) {
  ShowFirstOfThreeTabs();
  FormSplitWith(2);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlReplacingOtherPane(
                  Viewport(1), Target(1), "https://example.com/detail",
                  std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  // The link opened as Tab 501 in pane 1; the source pane stays active and
  // the replaced tab 2 stays open in Today.
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            SplitDisplay(101, 1, 501, /*active_pane=*/0));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(501), Tab(2), Tab(3)}));
  EXPECT_EQ(presentation.opened_urls,
            std::vector<std::string>{"https://example.com/detail"});
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SplitAFailedLinkToSplitOpensNothing) {
  ShowFirstOfThreeTabs();
  const DisplayedSplit split = FormSplitWith(2);
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlReplacingOtherPane(
                  Viewport(1), Target(2), "https://example.com/",
                  std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            std::make_optional<DisplayedPresentation>(split));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  // No URL, or a source that is not a shown pane, is refused before any tab
  // opens.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlReplacingOtherPane(Viewport(1), Target(1),
                                                    std::string(),
                                                    std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.OpenUrlReplacingOtherPane(
                  Viewport(1), Target(3), "https://a.test/", std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(presentation.opened_urls.size(), 1u);
  ExpectValid();
}

SavedSplitPresentation SavedPair(int first, int second,
                                 SplitLayout layout = SplitLayout::kStacked,
                                 double ratio = 0.3) {
  SavedSplitPresentation saved;
  saved.panes = {SavedSplitPresentation::Pane{Tab(first), "https://one.test/"},
                 SavedSplitPresentation::Pane{Tab(second), "https://two.test/"}};
  saved.layout = layout;
  saved.ratio = ratio;
  return saved;
}

TEST_F(WorkspaceCoordinatorTest, SavedSplitLoadsBothRowsWithTheSavedShape) {
  ShowFirstOfThreeTabs();
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                            SavedPair(8, 9), std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            SplitDisplay(101, 8, 9, /*active_pane=*/0));
  ASSERT_EQ(presentation.host_splits[HostHandle(1)].size(), 1u);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].layout,
            SplitLayout::kStacked);
  EXPECT_DOUBLE_EQ(presentation.host_splits[HostHandle(1)][0].ratio, 0.3);
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3), Tab(8), Tab(9)}));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SavedSplitRetriesAfterFourthPaneFails) {
  ShowFirstOfThreeTabs();
  auto saved = SavedPair(8, 9);
  saved.panes.push_back({Tab(10), "https://three.test/"});
  saved.panes.push_back({Tab(11), "https://four.test/"});
  saved.active_pane = 3;
  auto present = [&](WorkspaceCoordinator::TabSelectionCallback done) {
    coordinator.PresentSavedSplit(Viewport(1), Profile(1), saved, std::move(done));
  };
  presentation.fail_materialize = Tab(11);
  EXPECT_EQ(SplitOutcome(present), TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)), SpaceDisplay(1));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  EXPECT_EQ(SplitOutcome(present), TabSelectionOutcome::kSelected);
  ASSERT_EQ(presentation.host_splits[HostHandle(1)].size(), 1u);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)][0].tabs,
            (std::vector{Tab(8), Tab(9), Tab(10), Tab(11)}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SavedSplitWhoseRowFailsToLoadLeavesNeitherLoaded) {
  ShowFirstOfThreeTabs();
  presentation.fail_materialize = Tab(9);
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                            SavedPair(8, 9), std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(DisplayedIn(Viewport(1)), SpaceDisplay(1));
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  // A failed attach after both rows loaded unwinds them too.
  presentation.fail_next = true;
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                            SavedPair(8, 9), std::move(done));
            }),
            TabSelectionOutcome::kPresentationFailed);
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3)}));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  EXPECT_EQ(DisplayedIn(Viewport(1)), SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SavedSplitReusesLiveRowsAndAnExistingSplit) {
  ShowFirstOfThreeTabs();
  // Tab 2 is live, tab 9 is not: only tab 9 loads.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                            SavedPair(2, 9), std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.host_tabs[HostHandle(1)],
            (std::vector{Tab(1), Tab(2), Tab(3), Tab(9)}));
  // Presenting it again finds the split already formed: no second split.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                            SavedPair(2, 9), std::move(done));
            }),
            TabSelectionOutcome::kSelected);
  EXPECT_EQ(presentation.host_splits[HostHandle(1)].size(), 1u);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            SplitDisplay(101, 2, 9, /*active_pane=*/0));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, SavedSplitRefusesMalformedRequests) {
  ShowFirstOfThreeTabs();
  SavedSplitPresentation same = SavedPair(8, 8);
  SavedSplitPresentation bad_ratio = SavedPair(8, 9, SplitLayout::kStacked, 1.0);
  SavedSplitPresentation bad_pane = SavedPair(8, 9);
  bad_pane.active_pane = 2;
  SavedSplitPresentation no_url = SavedPair(8, 9);
  no_url.panes[1].url.clear();
  auto duplicate_last = SavedPair(8, 9);
  duplicate_last.panes.push_back({Tab(10), "https://three.test/"});
  duplicate_last.panes.push_back({Tab(9), "https://four.test/"});
  auto too_many = duplicate_last;
  too_many.panes.back().tab_id = Tab(11);
  too_many.panes.push_back({Tab(12), "https://five.test/"});
  for (SavedSplitPresentation request : {same, bad_ratio, bad_pane, no_url,
                                         duplicate_last, too_many,
                                         SavedSplitPresentation{}}) {
    EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
                coordinator.PresentSavedSplit(Viewport(1), Profile(1),
                                              std::move(request),
                                              std::move(done));
              }),
              TabSelectionOutcome::kInvalidRequest);
  }
  // Another profile's request is refused for this viewport.
  EXPECT_EQ(SplitOutcome([&](WorkspaceCoordinator::TabSelectionCallback done) {
              coordinator.PresentSavedSplit(Viewport(1), Profile(2),
                                            SavedPair(8, 9), std::move(done));
            }),
            TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(presentation.present_saved_calls, 0);
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, PeekToSplitMakesThePeekedPageTheTrailingPane) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);
  const PeekCommandTarget command{Viewport(1), Profile(1), Tab(7),
                                  target.generation, target.peek_tab_id};

  // With no page to show beside it the refusal costs no Peek.
  std::optional<PeekCommandOutcome> refused;
  coordinator.PromotePeekToSplit(
      command, std::string(),
      base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                        PeekCommandOutcome value) { *out = value; },
                     &refused));
  EXPECT_EQ(refused, PeekCommandOutcome::kInvalidRequest);
  EXPECT_NE(coordinator.state().FindPeek(target), nullptr);

  std::optional<PeekCommandOutcome> split;
  coordinator.PromotePeekToSplit(
      command, "https://anchor.test/post",
      base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                        PeekCommandOutcome value) { *out = value; },
                     &split));
  EXPECT_EQ(split, PeekCommandOutcome::kCommitted);
  EXPECT_EQ(coordinator.state().FindPeek(target), nullptr);
  EXPECT_EQ(presentation.opened_urls,
            std::vector<std::string>{"https://anchor.test/post"});
  // The favorite keeps its own tab. Tab 1, shown before it, is not a pane.
  EXPECT_EQ(presentation.favorites_tabs[Profile(1)], std::vector{Tab(7)});
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            std::make_optional<DisplayedPresentation>(DisplayedSplit{
                SplitIdOf(101),
                {DisplayedTab{Tab(501), false},
                 DisplayedTab{target.peek_tab_id, false}},
                /*active_pane=*/1}));
  ExpectValid();
}

TEST_F(WorkspaceCoordinatorTest, PeekToSplitReportsAPromotionWhoseSplitRefused) {
  Add(Space(1), Profile(1));
  AddViewport(Viewport(1));
  presentation.host_tabs[HostHandle(1)] = {Tab(1)};
  presentation.host_active[HostHandle(1)] = Tab(1);
  presentation.favorites_tabs[Profile(1)] = {Tab(7)};
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  coordinator.SelectTab(Viewport(1), TabTarget{Profile(1), Tab(7)});
  coordinator.OpenPeek(EligiblePeekIntent());
  ASSERT_TRUE(peek.last_creation);
  const PeekTarget target = peek.last_creation->target();
  coordinator.CompletePeekOpening(target, PeekResponseDecision::kCommitLive);
  const PeekCommandTarget command{Viewport(1), Profile(1), Tab(7),
                                  target.generation, target.peek_tab_id};
  // The page beside it can't open: the split refuses after the promotion.
  presentation.fail_next = true;
  std::optional<PeekCommandOutcome> outcome;
  coordinator.PromotePeekToSplit(
      command, "https://anchor.test/post",
      base::BindOnce([](std::optional<PeekCommandOutcome> *out,
                        PeekCommandOutcome value) { *out = value; },
                     &outcome));
  EXPECT_EQ(outcome, PeekCommandOutcome::kPromotedWithoutSplit);
  EXPECT_EQ(DisplayedIn(Viewport(1)),
            std::make_optional<DisplayedPresentation>(
                DisplayedTab{target.peek_tab_id, false}));
  ExpectValid();
}

// A page's pop-up. Every test keeps apart the tab the pop-up must lead back to
// and the one Chromium itself would activate.
class WorkspacePagePopupTest : public WorkspaceCoordinatorTest {
protected:
  // Viewport 1 shows tab 1 of tabs 1 to 3; tab 7 is a favorite.
  void SetUp() override {
    Add(Space(1), Profile(1));
    AddViewport(Viewport(1));
    presentation.host_tabs[HostHandle(1)] = {Tab(1), Tab(2), Tab(3)};
    presentation.host_active[HostHandle(1)] = Tab(1);
    presentation.favorites_tabs[Profile(1)] = {Tab(7)};
    coordinator.SelectSpace(Viewport(1), Space(1));
    CompleteSelectionWithHost(HostHandle(1));
    coordinator.SetFocusedViewport(Viewport(1));
    ASSERT_EQ(Shown(), SpaceDisplay(1));
  }

  std::optional<DisplayedPresentation> Shown(int viewport = 1) {
    return coordinator.state().FindViewport(Viewport(viewport))->displayed;
  }

  // The pop-up is already in the host, in the background.
  std::optional<TabSelectionOutcome> Open(int opener, int popup,
                                          bool may_split = true,
                                          int viewport = 1) {
    presentation.host_tabs[HostHandle(1)].push_back(Tab(popup));
    std::optional<TabSelectionOutcome> outcome;
    coordinator.PresentPagePopup(
        Viewport(viewport), Target(opener), Tab(popup), may_split,
        base::BindOnce([](std::optional<TabSelectionOutcome> *out,
                          TabSelectionOutcome value) { *out = value; },
                       &outcome));
    return outcome;
  }

  // The tab is gone and Chromium activated `next`; the viewport refreshes.
  void Close(int tab, int next, int viewport = 1) {
    std::erase(presentation.host_tabs[HostHandle(1)], Tab(tab));
    auto &splits = presentation.host_splits[HostHandle(1)];
    for (auto &split : splits) {
      std::erase(split.tabs, Tab(tab));
    }
    std::erase_if(splits,
                  [](const auto &split) { return split.tabs.size() < 2; });
    presentation.host_active[HostHandle(1)] = Tab(next);
    coordinator.RefreshPresentation(Viewport(viewport));
  }
};

TEST_F(WorkspacePagePopupTest, JoinsAtTheRightActiveAndGivesThePlaceBack) {
  EXPECT_EQ(Open(1, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SplitDisplay(101, 1, 20, /*active_pane=*/1));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(20));
  EXPECT_TRUE(presentation.split_mutations_were_suppressed);

  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(1));
  EXPECT_EQ(presentation.host_active[HostHandle(1)], Tab(1));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, StaysWhenItsOpenerClosesFirst) {
  Open(1, 20);
  Close(1, /*next=*/20);
  EXPECT_EQ(Shown(), SpaceDisplay(20));
  // No opener is left to go back to, so Chromium's own pick stands.
  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(3));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, JoinsASplitUntilItHasFourPanes) {
  presentation.host_splits[HostHandle(1)] = {{SplitIdOf(4), {Tab(1), Tab(2)}}};
  coordinator.RefreshPresentation(Viewport(1));
  const auto panes = [&] {
    std::vector<TabId> ids;
    for (const DisplayedTab *tab : coordinator.state()
                                       .FindViewport(Viewport(1))
                                       ->all_displayed_tabs()) {
      ids.push_back(tab->tab_id);
    }
    return ids;
  };
  const auto active = [&] {
    return coordinator.state()
        .FindViewport(Viewport(1))
        ->active_displayed_tab()
        ->tab_id;
  };
  EXPECT_EQ(Open(1, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(panes(), (std::vector{Tab(1), Tab(20), Tab(2)}));
  EXPECT_EQ(active(), Tab(20));
  EXPECT_EQ(Open(20, 21), TabSelectionOutcome::kSelected);
  EXPECT_EQ(panes(), (std::vector{Tab(1), Tab(20), Tab(21), Tab(2)}));

  // Four panes: the next one is a tab in front.
  EXPECT_EQ(Open(21, 22), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(22));
  Close(22, /*next=*/3);
  EXPECT_EQ(active(), Tab(21));
  // Chromium activates the first pane, not the opener.
  Close(21, /*next=*/1);
  EXPECT_EQ(active(), Tab(20));
  Close(20, /*next=*/2);
  EXPECT_EQ(panes(), (std::vector{Tab(1), Tab(2)}));
  EXPECT_EQ(active(), Tab(1));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, IsATabInFrontWhereNoPaneMayJoin) {
  presentation.has_room = false;
  EXPECT_EQ(Open(1, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(20));
  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(1));

  presentation.has_room = true;
  EXPECT_EQ(Open(1, 21, /*may_split=*/false), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(21));
  Close(21, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(1));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, OfAFavoriteIsATabThatLeadsBackToTheFavorite) {
  coordinator.SelectTab(Viewport(1), Target(7));
  ASSERT_EQ(Shown(), FavoriteDisplay(7));
  EXPECT_EQ(Open(7, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(20));
  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), FavoriteDisplay(7));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, NeverPullsBackSomeoneWhoMovedOn) {
  // Closed while another tab is shown.
  Open(1, 20);
  coordinator.SelectTab(Viewport(1), Target(3));
  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(3));
  // Opened by a page that isn't shown any more.
  EXPECT_EQ(Open(1, 21), TabSelectionOutcome::kInvalidRequest);
  EXPECT_EQ(Shown(), SpaceDisplay(3));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  // Selected by hand later, it still leads back to its opener.
  coordinator.SelectTab(Viewport(1), Target(21));
  Close(21, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, ClosedInAnotherSpaceTheOpenerIsThereOnReturn) {
  Add(Space(2), Profile(1));
  Open(1, 20, /*may_split=*/false);
  presentation.host_tabs[HostHandle(2)] = {Tab(30)};
  presentation.host_active[HostHandle(2)] = Tab(30);
  coordinator.SelectSpace(Viewport(1), Space(2));
  CompleteSelectionWithHost(HostHandle(2));
  ASSERT_EQ(Shown(), SpaceDisplay(30));
  Close(20, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(30));
  coordinator.SelectSpace(Viewport(1), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  EXPECT_EQ(Shown(), SpaceDisplay(1));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, StaysInItsOpenersWindow) {
  AddViewport(Viewport(2));
  coordinator.SelectSpace(Viewport(2), Space(1));
  CompleteSelectionWithHost(HostHandle(1));
  ASSERT_EQ(Shown(2), SpaceDisplay(2));
  // Viewport 2 has the focus; viewport 1's page opens and closes a pop-up.
  coordinator.SetFocusedViewport(Viewport(2));
  EXPECT_EQ(Open(1, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(1), SplitDisplay(101, 1, 20, /*active_pane=*/1));
  EXPECT_EQ(Shown(2), SpaceDisplay(2));
  Close(20, /*next=*/2);
  EXPECT_EQ(Shown(1), SpaceDisplay(1));
  EXPECT_EQ(Shown(2), SpaceDisplay(2));
  ExpectValid();
}

TEST_F(WorkspacePagePopupTest, IsATabWhenItsSplitCannotForm) {
  // The native effect fails.
  presentation.fail_next = true;
  EXPECT_EQ(Open(1, 20), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(20));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  Close(20, /*next=*/1);
  ASSERT_EQ(Shown(), SpaceDisplay(1));
  // The authority refuses it afterwards: the undo dissolves to the opener,
  // not to the pop-up the split had made active.
  presentation.refusable_split_next = true;
  EXPECT_EQ(Open(1, 21), TabSelectionOutcome::kSelected);
  EXPECT_EQ(Shown(), SpaceDisplay(21));
  EXPECT_TRUE(presentation.host_splits[HostHandle(1)].empty());
  EXPECT_TRUE(presentation.detach_calls.empty());
  Close(21, /*next=*/3);
  EXPECT_EQ(Shown(), SpaceDisplay(1));
  ExpectValid();
}

} // namespace
} // namespace tangent::workspace
