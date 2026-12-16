// Copyright 2026 The Tangent Authors
#include "base/command_line.h"
#include "base/test/scoped_command_line.h"
#include "components/sync/base/command_line_switches.h"
#include "components/sync/base/sync_util.h"
#include "components/version_info/channel.h"
#include "testing/gtest/include/gtest/gtest.h"
#include "url/gurl.h"

TEST(TangentSyncPolicy, NoChromiumTransport) {
  for (const char* url : {"", "https://sync.example.test/", "http://127.0.0.1/"}) {
    base::test::ScopedCommandLine scoped;
    auto* command = scoped.GetProcessCommandLine();
    command->AppendSwitchASCII(syncer::kSyncServiceURL, url);
    EXPECT_FALSE(syncer::IsSyncAllowedByFlag());
    EXPECT_TRUE(syncer::GetSyncServiceURL(*command, version_info::Channel::STABLE)
                    .is_empty());
  }
}
