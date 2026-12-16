// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_
#define TANGENT_BROWSER_SYNC_TANGENT_ACCOUNT_MAC_H_

#include <cstdint>
#include <string>

#include "ui/gfx/native_ui_types.h"

#ifdef __OBJC__
@class NSDictionary;
#endif

namespace tangent::account {
#ifdef __OBJC__
NSDictionary* LabRequestForTesting(NSDictionary* input);
NSDictionary* SnapshotForTesting();
void ApplyForTesting(NSDictionary* before, NSDictionary* result);
#endif

// Browser UI sequence. Called once after the native UI handshake.
void Start(uint8_t service);
void Present(gfx::NativeWindow owner);
void SpaceRemoved(const std::string& id);
}  // namespace tangent::account
#endif
