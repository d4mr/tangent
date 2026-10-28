// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/session/tangent_tab_restore_scope.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "components/sessions/core/tab_restore_types.h"
#include "testing/gtest/include/gtest/gtest.h"

namespace tangent {
namespace {

using sessions::tab_restore::Group;
using sessions::tab_restore::Split;
using sessions::tab_restore::Tab;
using sessions::tab_restore::Window;
using Entries = sessions::TabRestoreService::Entries;

constexpr char kSpaceA[] = "8b0f6e8c-1d2a-4b3c-9d4e-5f6a7b8c9d0e";
constexpr char kSpaceB[] = "1c2d3e4f-5a6b-4c7d-8e9f-0a1b2c3d4e5f";
constexpr char kFallback[] = "f0e1d2c3-b4a5-4968-8776-655443322110";

std::unique_ptr<Tab> TabIn(const std::string& space) {
  auto tab = std::make_unique<Tab>();
  if (!space.empty()) {
    tab->extra_data[kClosedTabSpaceKey] = space;
  }
  return tab;
}

template <typename Container>
std::unique_ptr<Container> ContainerOf(std::vector<std::string> spaces) {
  auto container = std::make_unique<Container>();
  for (const std::string& space : spaces) {
    container->tabs.push_back(TabIn(space));
  }
  return container;
}

// The production resolver's shape: a tag resolves to itself while its space
// lives; an untagged entry takes the caller's fallback.
std::string Resolve(const std::string& tag) {
  if (tag == kSpaceA || tag == kSpaceB) {
    return tag;
  }
  return tag.empty() ? std::string(kFallback) : std::string();
}

std::string OnlyA(const std::string& tag) {
  return tag == kSpaceA ? std::string(kSpaceA) : std::string();
}

// The space-scoped reopen covers splits and groups, not only lone tabs.
TEST(TangentTabRestoreScopeTest, ScopedReopenTakesTheNewestSplitOrGroup) {
  Entries entries;
  entries.push_back(ContainerOf<Split>({kSpaceA, kSpaceA}));
  const SessionID split_id = entries.back()->id;
  entries.push_back(TabIn(kSpaceA));

  std::optional<ClosedEntrySelection> selection =
      SelectNewestClosedEntry(entries, OnlyA, AppWindowEntries::kSkip);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids, std::vector<SessionID>{split_id});
  EXPECT_EQ(selection->space_id, kSpaceA);

  entries.pop_front();
  entries.push_front(ContainerOf<Group>({kSpaceA, kSpaceA, kSpaceA}));
  selection = SelectNewestClosedEntry(entries, OnlyA, AppWindowEntries::kSkip);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids,
            std::vector<SessionID>{entries.front()->id});
}

TEST(TangentTabRestoreScopeTest, ScopedReopenNeverTouchesAnotherSpace) {
  Entries entries;
  entries.push_back(TabIn(kSpaceB));
  entries.push_back(ContainerOf<Split>({kSpaceB, kSpaceB}));
  entries.push_back(TabIn(std::string()));
  entries.push_back(TabIn(kSpaceA));
  const SessionID own = entries.back()->id;

  const std::optional<ClosedEntrySelection> selection =
      SelectNewestClosedEntry(entries, OnlyA, AppWindowEntries::kSkip);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids, std::vector<SessionID>{own});
}

// One entry restores into one host: tabs of two spaces, or tagged next to
// untagged, are not split across hosts — the entry is refused whole.
TEST(TangentTabRestoreScopeTest, DisagreeingTagsRefuseTheEntry) {
  Entries entries;
  entries.push_back(ContainerOf<Group>({kSpaceA, kSpaceB}));
  entries.push_back(ContainerOf<Split>({kSpaceA, std::string()}));
  EXPECT_FALSE(
      SelectNewestClosedEntry(entries, Resolve, AppWindowEntries::kRestore));
  EXPECT_FALSE(SelectClosedEntryById(entries, entries.front()->id, Resolve));
}

// History › Recently Closed restores the entry it names into that entry's
// space, wherever the window currently is.
TEST(TangentTabRestoreScopeTest, NamedEntryRestoresIntoItsOwnSpace) {
  Entries entries;
  entries.push_back(TabIn(kSpaceA));
  entries.push_back(TabIn(kSpaceB));
  const SessionID named = entries.back()->id;

  const std::optional<ClosedEntrySelection> selection =
      SelectClosedEntryById(entries, named, Resolve);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids, std::vector<SessionID>{named});
  EXPECT_EQ(selection->space_id, kSpaceB);
}

// A tab named inside a group restores alone, into its own space.
TEST(TangentTabRestoreScopeTest, NamedTabInsideAGroupRestoresAlone) {
  Entries entries;
  entries.push_back(ContainerOf<Group>({kSpaceB, kSpaceB}));
  const SessionID inner =
      static_cast<const Group&>(*entries.front()).tabs[1]->id;

  const std::optional<ClosedEntrySelection> selection =
      SelectClosedEntryById(entries, inner, Resolve);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids, std::vector<SessionID>{inner});
  EXPECT_EQ(selection->space_id, kSpaceB);
}

// A Tangent window never holds tabs, so a normal Window entry restores its
// tabs one by one into the fallback space's host — never as a new window.
TEST(TangentTabRestoreScopeTest, NormalWindowRestoresItsTabsIntoAHost) {
  Entries entries;
  entries.push_back(ContainerOf<Window>({std::string(), std::string()}));
  const auto& window = static_cast<const Window&>(*entries.front());

  const std::optional<ClosedEntrySelection> selection =
      SelectNewestClosedEntry(entries, Resolve, AppWindowEntries::kRestore);
  ASSERT_TRUE(selection);
  EXPECT_FALSE(selection->app_window);
  EXPECT_EQ(selection->restore_ids,
            (std::vector<SessionID>{window.tabs[0]->id, window.tabs[1]->id}));
  EXPECT_EQ(selection->space_id, kFallback);
}

// An untagged entry with no space to fall back to is not restored anywhere.
TEST(TangentTabRestoreScopeTest, UnresolvableEntryIsSkipped) {
  Entries entries;
  entries.push_back(TabIn(std::string()));
  entries.push_back(TabIn(kSpaceA));
  const SessionID tagged = entries.back()->id;
  const auto no_fallback = [](const std::string& tag) {
    return tag.empty() ? std::string() : Resolve(tag);
  };

  const std::optional<ClosedEntrySelection> selection =
      SelectNewestClosedEntry(entries, no_fallback,
                              AppWindowEntries::kRestore);
  ASSERT_TRUE(selection);
  EXPECT_EQ(selection->restore_ids, std::vector<SessionID>{tagged});
  EXPECT_FALSE(
      SelectClosedEntryById(entries, entries.front()->id, no_fallback));
}

TEST(TangentTabRestoreScopeTest, AppWindowIsItsOwnWindowAndNeverScoped) {
  Entries entries;
  auto app = ContainerOf<Window>({std::string()});
  app->app_name = "_crx_app";
  entries.push_back(std::move(app));

  const std::optional<ClosedEntrySelection> restored =
      SelectNewestClosedEntry(entries, Resolve, AppWindowEntries::kRestore);
  ASSERT_TRUE(restored);
  EXPECT_TRUE(restored->app_window);
  EXPECT_TRUE(restored->space_id.empty());
  EXPECT_FALSE(
      SelectNewestClosedEntry(entries, OnlyA, AppWindowEntries::kSkip));
}

}  // namespace
}  // namespace tangent
