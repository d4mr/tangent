# Copyright 2026 The Tangent Authors. All rights reserved.
"""Build a separate, disabled regression control in the test output directory."""
from pathlib import Path
import sys

connection, bookmarks, passwords, output = map(Path, sys.argv[1:])
source = connection.read_text()
clear = "    pending_.clear();"
assert source.count(clear) == 1
broken = source.replace(clear, "")
marks = "".join(line for line in bookmarks.read_text().splitlines(True)
                if not line.startswith("constexpr char kPage"))
logins = passwords.read_text()
test = (
    "#define SyncConnection UnreleasedPageConnection\n"
    + broken
    + marks[:marks.index("TEST_F(Bookmarks, LocalTreeOnly)")]
    + marks[marks.index("void RejectedPage("):marks.index("TEST_F(Bookmarks, StopAndRestart")]
    + "} }\n"
    + logins[:logins.index("// Drive the processor alone")]
    + logins[logins.index("using sync_test::AccountPtr;"):logins.index("TEST_F(Connected, JoinAndReopen)")]
    + logins[logins.index("TEST_F(Connected, FreshStart"):logins.index("TEST_F(Connected, JoinFetches")]
    + "} }\n"
)
output.write_text(test.replace("class Bookmarks :", "class DISABLED_RejectedBookmarks :")
                  .replace("TEST_F(Bookmarks,", "TEST_F(DISABLED_RejectedBookmarks,")
                  .replace("class Connected :", "class DISABLED_RejectedPasswords :")
                  .replace("Connected::Reported", "DISABLED_RejectedPasswords::Reported")
                  .replace("TEST_F(Connected,", "TEST_F(DISABLED_RejectedPasswords,"))
