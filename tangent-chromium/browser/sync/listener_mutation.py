# Copyright 2026 The Tangent Authors. All rights reserved.
"""Generate disposable native negative controls for the sync unit target."""

from pathlib import Path
import sys


def generate(source, destination, replacements):
    text = Path(source).read_text()
    for old, new in replacements:
        assert text.count(old) == 1, old
        text = text.replace(old, new)
    Path(destination).write_text('#include <cstdlib>\n' + text)


generate(sys.argv[1], sys.argv[3], [
    ('blocked_.clear();', 'if (!getenv("H_REINCLUDE")) blocked_.clear();'),
    ('if (!allowed_.Run(Source(*c))) {', 'if (!getenv("H_POLICY") && !allowed_.Run(Source(*c))) {'),
    ('auto id = *Key(row.GetDict());', 'if (getenv("H_REPLACE") && c->Name() == "ticket") continue; if (getenv("H_RECONNECT") && c->Value() == "after-loss") continue; auto id = *Key(row.GetDict());'),
    ('cause = "expired";', 'cause = getenv("H_EXPIRY") ? "explicit" : "expired";'),
    ('if (Send(std::move(event))) {\n      ++version_;', 'if (Send(std::move(event))) {\n      if (!getenv("H_RACE")) ++version_;'),
    ('cause = "explicit";', 'cause = getenv("H_CLEAR") ? "expired_overwrite" : "explicit";'),
    ('cause = "expired_overwrite";', 'cause = getenv("H_LOGOUT") ? "explicit" : "expired_overwrite";'),
    ('event.Set("site", site);', '''if (getenv("H_DELAY") && event.FindString("cause") && *event.FindString("cause") == "explicit") return;
    event.Set("site", site);'''),
    ('event.Set("at", static_cast<double>(', 'event.Set("at", (getenv("H_REFUSAL") ? 120000 : 0) + static_cast<double>('),
    ('if (c.IsPartitioned()) {', 'if (c.IsPartitioned() && !getenv("H_PARTITION")) {'),
    ('if (cookies_.contains(*id))', 'if (!getenv("H_REMOVAL") && cookies_.contains(*id))'),
    ('for (const auto& session : sessions)', 'if (!getenv("H_BOUND")) for (const auto& session : sessions)'),
    ('if (!row || !allowed_.Run(Source(cookie)) ||\n        info.cause', 'if (!row || (!getenv("H_POLICY") && !allowed_.Run(Source(cookie))) ||\n        info.cause'),
    ('if (!row || !allowed_.Run(Source(cookie)) ||\n          !cookies_', 'if (!row || (!getenv("H_POLICY") && !allowed_.Run(Source(cookie))) ||\n          !cookies_'),
])

generate(sys.argv[2], sys.argv[4], [
    ('i == strip.active_index()', 'getenv("H_ACTIVE") || i == strip.active_index()'),
    ('if (phase_ != Phase::kIdle)', 'if (getenv("H_RESTORE") && phase_ == Phase::kLoading) phase_ = Phase::kIdle; if (phase_ != Phase::kIdle)'),
    ('url.has_username() ||\n      url.has_password()', '(!getenv("H_ADDRESS") && (url.has_username() || url.has_password()))'),
    ('if (!split) {', 'if (!split || getenv("H_SPLIT")) {'),
    ('if (!label.empty())', 'if (!getenv("H_LABEL") && !label.empty())'),
    ('if (!icon.valid ||', 'if (getenv("H_ICON") || !icon.valid ||'),
    ('auto data = base::WriteJson(report);', 'if (getenv("H_OWNER")) report.Set("profile", "other"); auto data = base::WriteJson(report);'),
])
