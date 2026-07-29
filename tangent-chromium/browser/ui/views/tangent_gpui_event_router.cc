// Copyright 2026 The Tangent Authors

#include "tangent/browser/ui/views/tangent_gpui_event_router.h"

#include <algorithm>
#include <array>
#include <optional>
#include <string>

#include "base/json/json_reader.h"
#include "tangent/browser/ui/tangent_event_names.h"

namespace tangent {

bool HasGpuiEventHandler(std::string_view type) {
  static constexpr auto kHandledNames = std::to_array<std::string_view>({
#define TANGENT_GPUI_EVENT_HANDLER(event, method) events::event,
#include "tangent/browser/ui/views/tangent_gpui_event_handlers.inc"
#undef TANGENT_GPUI_EVENT_HANDLER
  });
  return std::ranges::find(kHandledNames, type) != kHandledNames.end();
}

GpuiEventRouteResult ParseAndRouteGpuiEvent(std::string_view event_json,
                                            GpuiEventSink* sink) {
  if (event_json.size() > kMaxGpuiEventBytes) {
    return GpuiEventRouteResult::kTooLarge;
  }
  std::optional<base::Value> parsed =
      base::JSONReader::Read(std::string(event_json), base::JSON_PARSE_RFC);
  if (!parsed) {
    return GpuiEventRouteResult::kInvalidJson;
  }
  if (!parsed->is_dict()) {
    return GpuiEventRouteResult::kNotDictionary;
  }
  const base::DictValue& event = parsed->GetDict();
  const std::string* type = event.FindString("type");
  if (!type) {
    return GpuiEventRouteResult::kMissingType;
  }
  const auto known = std::ranges::find(events::kAll, *type);
  if (known == events::kAll.end()) {
    return GpuiEventRouteResult::kUnknownType;
  }
  if (sink) {
    sink->DispatchGpuiEvent(*known, event);
  }
  return GpuiEventRouteResult::kDispatched;
}

}  // namespace tangent
