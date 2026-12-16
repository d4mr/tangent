// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_
#define TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_

#include <cstdint>

namespace tangent::account {
// Browser UI sequence. Called once after the native UI handshake.
void Start(uint8_t service);
void Present();
}  // namespace tangent::account
#endif
