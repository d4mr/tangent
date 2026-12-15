// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_
#define TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_

#include <cstdint>
#include "components/sync/service/sync_service_impl.h"

class Profile;

namespace tangent::account {
// Browser UI sequence. Called once after the native UI handshake.
void Start(uint8_t service);
void Present();
bool Admitted(Profile* profile);
bool Configure(Profile* profile, syncer::SyncServiceImpl::InitParams& params);
}  // namespace tangent::account
#endif
