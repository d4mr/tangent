// Copyright 2026 The Tangent Authors
// Use of this source code is governed by the MIT license in the LICENSE file.

#include "tangent/browser/surfaces/tangent_surface.h"

#include <utility>

namespace tangent::surfaces {

SurfaceAnswer::SurfaceAnswer(SurfaceAction action,
                             std::vector<uint64_t> choices)
    : action(action), choices(std::move(choices)) {}
SurfaceAnswer::SurfaceAnswer(Credentials credentials)
    : action(SurfaceAction::kSignIn), credentials(std::move(credentials)) {}
SurfaceAnswer::SurfaceAnswer(FindQuery query)
    : action(SurfaceAction::kFind), query(std::move(query)) {}
SurfaceAnswer::SurfaceAnswer(const SurfaceAnswer&) = default;
SurfaceAnswer& SurfaceAnswer::operator=(const SurfaceAnswer&) = default;
SurfaceAnswer::~SurfaceAnswer() = default;

FedCmFacts::FedCmFacts() = default;
FedCmFacts::FedCmFacts(const FedCmFacts&) = default;
FedCmFacts& FedCmFacts::operator=(const FedCmFacts&) = default;
FedCmFacts::~FedCmFacts() = default;
FedCmFacts::Account::Account() = default;
FedCmFacts::Account::Account(const Account&) = default;
FedCmFacts::Account& FedCmFacts::Account::operator=(const Account&) = default;
FedCmFacts::Account::~Account() = default;

bool RendersOverPeek(const SurfaceFacts& facts) {
  if (const auto* bar = std::get_if<InfoBarFacts>(&facts)) {
    return bar->allow_in_peek;
  }
  return std::holds_alternative<FindFacts>(facts);
}

}  // namespace tangent::surfaces
