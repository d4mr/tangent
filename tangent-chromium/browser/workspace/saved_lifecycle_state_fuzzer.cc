// Copyright 2026 The Tangent Authors

#include "tangent/browser/workspace/saved_lifecycle_state.h"

#include <fuzzer/FuzzedDataProvider.h>
#include <stddef.h>
#include <stdint.h>

#include <algorithm>
#include <set>
#include <string>
#include <vector>

#include "base/check.h"
#include "base/check_op.h"

namespace tangent::workspace {
namespace {

constexpr size_t kPoolSize = 16;

std::string Saved(size_t index) {
  return "saved-" + std::to_string(index % kPoolSize);
}

std::string Tab(size_t index) {
  return "tab-" + std::to_string(index % kPoolSize);
}

void Audit(const SavedLifecycleState &state) {
  std::string error;
  CHECK(state.Validate(&error)) << error;

  std::set<std::string> saved_tabs;
  for (const auto &[saved_id, row] : state.rows()) {
    CHECK_EQ(saved_id, row.saved_id);
    CHECK(saved_tabs.insert(row.tab_id).second);
    const bool loaded = std::ranges::find(state.host_order(), row.tab_id) !=
                        state.host_order().end();
    CHECK_EQ(state.IsLoaded(saved_id), loaded);
    CHECK_EQ(state.IsFavorite(saved_id),
             loaded ? state.IsHostPinned(row.tab_id)
                    : row.unloaded_favorite.value_or(false));
  }

  std::vector<std::string> today;
  for (const std::string &tab_id : state.host_order()) {
    if (!saved_tabs.contains(tab_id)) {
      today.push_back(tab_id);
    }
  }
  CHECK(state.TodayProjection() == today);
}

} // namespace
} // namespace tangent::workspace

extern "C" int LLVMFuzzerTestOneInput(const uint8_t *data, size_t size) {
  using namespace tangent::workspace;
  FuzzedDataProvider provider(data, size);
  SavedLifecycleState state;

  size_t operations = 0;
  while (provider.remaining_bytes() && operations++ < 1024) {
    const uint8_t opcode = provider.ConsumeIntegral<uint8_t>() % 10;
    const size_t a = provider.ConsumeIntegral<uint8_t>();
    const std::string saved = Saved(a);
    const std::string tab = Tab(a);
    switch (opcode) {
    case 0:
      state.AddRow(saved, tab);
      break;
    case 1:
      state.Materialize(saved);
      break;
    case 2:
      state.SetFavorite(saved, provider.ConsumeBool());
      break;
    case 3:
      state.BeginUnload(saved);
      break;
    case 4:
      state.FinishUnload(tab, provider.ConsumeBool());
      break;
    case 5:
      state.RemoveRow(saved);
      break;
    case 6:
      state.AddOrdinaryTab(tab, provider.ConsumeBool());
      break;
    case 7:
      state.CloseOrdinaryTab(tab);
      break;
    case 8:
      state.Activate(tab);
      break;
    case 9:
      state.RemoveGroup();
      break;
    }
    Audit(state);
  }
  Audit(state);
  return 0;
}
