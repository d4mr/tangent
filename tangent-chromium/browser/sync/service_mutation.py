# Copyright 2026 The Tangent Authors. All rights reserved.
"""Build a test-only pair of native owners without pending-key recording."""
from pathlib import Path
import sys

backend, storage, tests, out = map(Path, sys.argv[1:])
source = storage.read_text()
local = 'delegate_->SetSyncWrite(value_store::QuotaEnforcer::SyncWrite::kLocal);'
assert source.count(local) == 1
source = source.replace(local, '''if (!base::CommandLine::ForCurrentProcess()->HasSwitch("no-pending-keys")) {
      ''' + local + '''
    }''')
out.write_text('''#include "base/command_line.h"
#define SyncStorageBackend TestSyncStorageBackend
#define SyncableSettingsStorage TestSyncableSettingsStorage
''' + source + '\n' + backend.read_text() + '\n' + tests.read_text())
