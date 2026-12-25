#!/usr/bin/env python3
"""Break one rule at a time in private copies. A test failure must expose each break.

    tests/break_rules.py [archived|cookies|random|orders|history|decisions|live|resume|browsers]
    tests/break_rules.py "wins a tie"    only rules with that in their name
    tests/break_rules.py --since HEAD~1 --jobs 8

--since compares the working tree with a commit. Select changed rule definitions,
all rules in changed files and whole groups whose tests changed. Without it,
sync/check.sh long checks every rule.
"""
import argparse
import ast
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading

# What breaks, the file, the code, and the broken code.
EVENTS = "cookies/events.rs"
COOKIES = [
    ("a delayed event puts a marker before an earlier one", "cookies.rs", "Ok(now + (latest + 1 - self.engine.corrected(now)?).max(0))", "Ok(now)"),
    ("an obsolete join comes back after sign-out", "cookies.rs", "if joined && c.time <= cutoff { return Ok(None); }", ""),
    ("a sleeping device keeps a login whose replacement ended", "cookies.rs", " || replacement > next.moved", ""),
    ("an ended replacement clears a later join again", "cookies.rs", "next.moved.max(replacement)", "next.moved"),
    ("an unrecognized manual clear is undone", EVENTS, "if cause == Cause::Explicit {", "if false {"),
    ("deleting another account's cookie ends this sign-in", EVENTS, "c.value != cookie.value", "false"),
    ("a sign-in wakes every exchange", "cookies.rs", "if !markers.is_empty() { self.engine.applied(&markers)?; }", "drop(markers);"),
    ("re-enabling cookies revives a queued event", "engine.rs", "cookies::Journal::discard_excluded(&tx, &key, &self.choice)?;", "let _ = key;"),
    ("policy only hides an already started replacement", "cookies.rs", "blocked.contains(&site) || paused.contains(&site)", "paused.contains(&site)"),
    ("a new login publishes a partial replacement", EVENTS, "if state.switching { return self.staged(site, &next).leave", "if false { return self.staged(site, &next).leave"),
    ("the listener drains past the read barrier", "cookies/journal.rs", "AND number <= ? ORDER BY", "AND ? >= 0 ORDER BY"),
    ("each removal is forgotten on restart", EVENTS, "obs.removed.push(cookie);", "drop(cookie);"),
    ("an explicit clear is sent to other devices", EVENTS, "cause == Cause::Explicit && obs.here.is_empty()", "false"),
    ("the last site removal counts as a local clear", EVENTS, "}).signed_out(site, now);", "}).leave(Vec::new(), site, now);"),
    ("a copied credential ends a working sign-in", EVENTS, "if obs.copied.is_some_and", "if false && obs.copied.is_some_and"),
    ("the refusal is hidden after restart", EVENTS, "Observation { paused: true,", "Observation { paused: false,"),
    ("a password alone starts a new sign-in", EVENTS, "obs.used.zip(obs.fresh).is_some_and(|(used, fresh)| used.abs_diff(fresh) < MINUTE)", "obs.used.is_some()"),
    ("a new key hides an observed deletion", EVENTS, " && old != json!(cookie)", ""),
    ("an expired overwrite is a person clearing cookies", EVENTS, "if cause == Cause::Explicit &&", "if matches!(cause, Cause::Explicit | Cause::ExpiredOverwrite) &&"),
    ("a set is forgotten between events", EVENTS, "obs.set.push(cookie);", "drop(cookie);"),
    ("starting again counts as joining", "cookies.rs", "cookies.is_empty() || known.contains(site) ||", "cookies.is_empty() || self.site(site)?.sign_in.is_some() ||"),
    ('joining replaces cookies', 'cookies.rs', '} else if over || (next.sign_in.is_none() && !has_cookies(&site)) {', '} else {'),
    ('joining ignores the current sign-in', 'cookies.rs', 'match self.current(site, &ended)? {', 'match None::<SignIn> {'),
    ('joining later follows older sign-ins', 'cookies.rs', 'Some(_) => self.leave(Vec::new(), site, now)?,', 'Some(_) => self.save(Vec::new(), site, &Site::default(), now)?,'),
    ('a joined sign-in competes with a real one', 'cookies.rs', '[("sign-in", false), ("sign-in-joined", true)]', '[("sign-in-joined", true), ("sign-in", false)]'),
    ('signing out is not recorded', 'cookies.rs', 'here.map(', 'here.filter(|_| false).map('),
    ('signing out ends the sign-in that is arriving', 'cookies.rs', 'let here = if state.switching { state.was } else { state.sign_in };', 'let here = state.sign_in;'),
    ('signing out while another sign-in arrives ends nothing', 'cookies.rs', 'next.was = state.sign_in;', 'next.was = None;'),
    ('signing out is undone by a sign-in that was on its way', 'cookies.rs', 'moved = moved.max(self.engine.get(&Key::new(kind, self.profile, site))?.map_or(0, |c| c.time));', '_ = kind;'),
    ('quitting halfway is forgotten', 'cookies.rs', 'next = Site { sign_in: Some(c.id), moved: c.time, switching: true, ..next };', 'next = Site { sign_in: Some(c.id), moved: c.time, switching: !has_cookies(&site), ..next };'),
    ('cookies changed while switching are sent', 'cookies.rs', 'if state.switching {\n            return Ok(());', 'if false {\n            return Ok(());'),
    ('an older sign-in wins', 'cookies.rs', ' && c.time > next.moved)', ')'),
    ('own snapshot overrides arrived cookies', 'cookies.rs', '!= Some(&new) && !waiting.contains(&key) {', '!= Some(&new) {'),
    ('cookies keep one shared ID', 'cookies.rs', 'let id = new_id();', 'let id = String::from("1");'),
    ("a late report restores cleared cookies", EVENTS, "if state.sign_in != change.sign_in || state.switching != change.clear { return Ok(()); }", ""),
    ('cookies of a site that is not shared any more are sent', 'engine.rs', 'unwanted.push(id);', 'if false { unwanted.push(id); }'),
    ('the sign-in of a site that was not shared for a while is kept', 'engine.rs', 'for site in sites.iter().filter(|s| !self.choice.wants(s)) {', 'for site in sites.iter().filter(|_| false) {'),
    ('sign-in goes out before its cookies', 'cookies.rs', 'edits.push((Key::new(kind, self.profile, site), json!({"id": id})));', 'edits.insert(0, (Key::new(kind, self.profile, site), json!({"id": id})));'),
]
ENGINE = [
    ("an upload is followed by another look", "engine.rs", "        self.confirmed.clear();\n        Ok(Progress::Idle)\n", "        self.confirmed.clear();\n        Ok(Progress::More)\n"),
    ('an older recorded edit wins', 'engine.rs', '!wins(&new.key.kind, (new.deleted, time), c)', 'time == c.time'),
    ('a recorded edit wins a tie', 'engine.rs', '!wins(&new.key.kind, (new.deleted, time), c)', 'time < c.time'),
    ('the recorder ignores the base time', 'engine.rs', '.max(base.unwrap_or(0) + 1)', '.max(1)'),
    ('a late confirmation hides a different record at the same time', 'engine.rs', 'self.receipt(&c).1 == *digest', 'true'),
    ('equal times: own wins', 'engine.rs', '{ gone } else { time > theirs.time }', '{ gone } else { time >= theirs.time }'),
    ('missing items are not sent again', 'engine.rs', 'if !whole.records.contains_key(&id) {\n                tx.execute', 'if false {\n                tx.execute'),
    ('a new master key makes everything here look changed', 'engine.rs', 'set(&tx, LOCAL_KEY, local.seal(&account, &self.session.master))?;', '_ = local;'),
    ('joining stamps before comparing', 'engine.rs', 'tx.execute("UPDATE items SET time = 0 WHERE id = ?", [c.key.id(&self.session.master).0])?;', ''),
    ('position saved without its items', 'engine.rs', 'set(&tx, "position", position as i64)?;\n        Ok', 'set(&tx, "position", position as i64 + 1)?;\n        Ok'),
    ('newer formats are ignored', 'engine.rs', 'tx.execute("INSERT OR IGNORE INTO newer VALUES (?)", [record.id.0])?;', ''),
    ('newer list kept after a full read', 'engine.rs', 'tx.execute("DELETE FROM newer", [])?;', ''),
    ('full read never repeated for a new store', 'engine.rs', 'Err(Error::StoreChanged) => self.read_everything().map(|_| (Progress::More, false)),', 'Err(Error::StoreChanged) => Ok((Progress::More, false)),'),
    ('edit time can go back', 'engine.rs', 'let time = now.max(old.as_ref().map_or(1, |c| c.time + 1));', 'let time = now.max(1);'),
    ('unreadable records are trusted', 'engine.rs', '            tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [record.id.0])?;\n            return Ok(());\n        };', '            return Ok(());\n        };'),
    ('key change drops unknown kinds', 'engine.rs', 'key).ok()).collect();\n        all.sort_by', 'key).ok()).filter(|c| self.choice.wants(&c.key)).collect();\n        all.sort_by'),
    ('what cannot be read here stays', 'engine.rs', 'drop_unreadable(&tx, &self.session)?;', ''),
    ('what cannot be read here is sent', 'engine.rs', "self.unseal(&id, &kind, sealed.clone())?; // what can't be read here can't be read anywhere", 'Contents::deletion(Key::new(&kind, "", ""), 1, None);'),
    ('what cannot be read here is missing', 'engine.rs', 'set(&self.db, "read everything", true)?;\n        Err(Error::Unreadable)', 'Ok(Contents::deletion(Key::new(kind, "", ""), 1, None))'),
    ('an edit hides what arrived before it', 'engine.rs', '!new.deleted && (arrived || in_itself)', '!new.deleted && in_itself'),
    ('an older app overwrites a newer record', 'engine.rs', '"waiting AND id NOT IN (SELECT id FROM newer)"', '"waiting"'),
    ('old local version wins over deletion after joining', 'engine.rs', 'let time = mine.time.max(theirs.map_or(1, |t| t.time + 1));', 'let time = mine.time;'),
]

ORDERS = [
    ("a deleted profile comes back", "engine.rs", "if stays_deleted(kind) && gone != theirs.deleted { gone } else { time > theirs.time }", "time > theirs.time"),
    ("the last profile is deleted before there's a new one", "engine.rs", " AND EXISTS(SELECT 1 FROM items WHERE kind = 'profile' AND NOT gone)", ""),
    ("what was unsent in a deleted profile is sent", "engine.rs", "        empty(tx, session, &c.key.name)?;\n", ""),
    ("what others add to a deleted profile stays", "engine.rs", "return put(tx, &self.session, &gone_with_profile(&theirs), !theirs.deleted, false);", "return put(tx, &self.session, &theirs, false, false);"),
]

RESUME = [
    ("a cut download starts again", "engine.rs", "                self.unfinished = part;\n", ""),
    ("a page is asked for twice", "engine.rs", "whole.last = end.unwrap_or(0);", "whole.last = end.unwrap_or(0) - 1;"),
    ("uploads are left out where a download was cut", "engine.rs", "(Some(p.store), p.last)", "(Some(p.store), p.last + 1)"),
    ("what arrived before the cut is left out", "engine.rs", "                self.unfinished = part;\n", "                self.unfinished = part.map(|p| Whole { records: BTreeMap::new(), ..p });\n"),
    ("two stores are mixed", "engine.rs", ("(Some(p.store), p.last)", "page.store != whole.store || "), ("(store, p.last)", "")),
    ("a store that turns out to be another one is mixed in", "engine.rs", "page.store != whole.store || ", ""),
    ("two master keys are mixed", "engine.rs", "page.key != whole.key || ", ""),
    ("a store that went back is mixed with what it had", "engine.rs", " || page.last < whole.last {", " {"),
    ("a part is kept after an answer that makes no sense", "engine.rs", "Err(why @ Error::Later(_)) => {", "Err(why) => {"),
    ("someone who asks for a full read gets an old part", "engine.rs", "        self.unfinished = None; // whoever asks wants to know what the account has now\n", ""),
    ("a part is kept for ever", "engine.rs", ".filter(|part| now().abs_diff(part.begun) < DAY as u64)", ""),
    ("a part is kept when no full read is due", "engine.rs", "            self.unfinished = None;\n            match", "            match"),
    ("the wait grows while a download gets further", "live.rs", "if self.engine.got_to() > before {", "if false {"),
    ("the wait never grows", "live.rs", "if self.engine.got_to() > before {", "if true {"),
]

LIVE = [
    ("a dead connection isn't noticed", "live.rs", "if open.asked || open.since.is_none() {", "if open.since.is_none() {"),
    ("a closed socket isn't opened again", "live.rs", "FromSocket::Closed => self.lost_socket(),", "FromSocket::Closed => self.due = None,"),
    ("what was uploaded while the socket opened is missed", "live.rs", "self.sync_within(Duration::ZERO); // for what", "// for what"),
    ("a gap in the socket's messages is ignored", "live.rs", "_ => {\n                            self.complete = false;\n                            self.sync_within(Duration::ZERO);", "_ => {"),
    ("no wait after a failure", "live.rs", "self.not_before = Some(Instant::now() + wait);\n                self.sync_within(wait);", "self.sync_within(Duration::ZERO);"),
    ("no new try after a failure", "live.rs", "self.sync_within(wait);", "let _ = wait;"),
    ("each change is sent by itself", "live.rs", "self.sync_when_due(after.1, self.pace.at_once);", "self.sync_when_due(after.1, Duration::ZERO);"),
    ("open tabs are sent each time they change", "engine.rs", '        "tabs" => Some(c.deleted),\n', ""),
    ("something urgent takes everything along", "engine.rs", "let all = all || self.db", "let all = true || self.db"),
    ("each one waits for its own time", "engine.rs", "now + length - (now - start).rem_euclid(length)", "now + length - (now - start).rem_euclid(length) * 0"),
    ("a site's cookies arrive one by one", "engine.rs", '!(kind == "cookie" && sites.contains(', '!(false && sites.contains('),
    ("what waits stays behind when its space is deleted", "engine.rs", "all || self.db.query_row(&closes, [], |r| r.get(0))?", "all"),
    ("history is sent at once", "live.rs", "self.engine.unhurried = when == When::Soon;", "self.engine.unhurried = false;"),
    ("a cookie is sent each time it changes", "engine.rs", '        "cookie" => Some(cookies::removes(c)),\n', ''),
    ("removing a cookie waits", "engine.rs", "(*removed || !removes)", "(*removed || true || removes)"),
    ("setting and removing a cookie over and over is sent each time", "engine.rs", "(*removed || !removes)", "(!*removed && !removes)"),
    ("another change starts the time again", "engine.rs", "earlier.map_or(due, |earlier| earlier.min(due))", "earlier.map_or(due, |_| now + self.patience)"),
    ("a cookie that went along with another one goes again", "engine.rs", 'tx.execute("INSERT OR REPLACE INTO cookies_sent VALUES (?, ?, ?)", params![record.id.0, at, removed])?;', 'tx.execute("INSERT OR IGNORE INTO cookies_sent VALUES (?, ?, ?)", params![record.id.0, at, removed])?;'),
    ("what waits for its time is only sent with something urgent", "live.rs", "self.sync_when_due(self.engine.held_until(), Duration::ZERO);\n                let newer", "let newer"),
    ("signing out leaves what was only waiting for its time", "live.rs", "while !self.signed_out && self.step(true) {}", ""),
    ("a connected device looks before each upload", "live.rs", "let complete = connected && self.complete &&", "let complete = false && connected && self.complete &&"),
    ("a device that was turned away doesn't look", "engine.rs", "Err(Error::Behind) => Ok((Progress::More, false)),", "Err(Error::Behind) => Ok((Progress::More, true)),"),
    ("the time starts again with every start", "engine.rs", 'tx.execute("DELETE FROM held WHERE id NOT IN (SELECT id FROM items WHERE waiting)", [])?;', 'tx.execute("DELETE FROM held", [])?;'),
    ("something urgent waits with the history", "live.rs", "self.due.map_or(at, |d| d.min(at))", "self.due.unwrap_or(at)"),
    ("quitting forgets the last change", "live.rs", "while !self.signed_out && self.engine", "while false && self.engine"),
    ("quitting waits for a server that hangs", "live.rs", "answer.recv_timeout(end.saturating_duration_since(Instant::now())).ok()", "answer.recv().ok()"),
    # Both before spawning and in the thread itself.
    ("a call starts after the stop", "live.rs", ("state.end.is_some_and(|end| end <= Instant::now())", "if gate.over() { Err(NoAnswer) }"), ("false", "if false { Err(NoAnswer) }")),
    ("a socket opens after the stop", "live.rs", "if self.socket.is_none() && !self.net.gate.over() {", "if self.socket.is_none() {"),
    ("keeps calling after it was signed out", "live.rs", "(self.signed_out, self.socket) = (true, None);", "self.socket = None;"),
    ("a stopped version keeps its socket", "live.rs", "self.socket = None;\n                self.set_state(State::Stopped);", "self.set_state(State::Stopped);"),
    ("a stopped version keeps calling", "live.rs", "self.not_before = Some(Instant::now() + self.pace.look);\n                self.sync_within(self.pace.look);", "self.sync_within(self.pace.retry);"),
]

HISTORY = [
    ("a different password copy hides the local password", "engine.rs", "!differs(&copy, &saved)", "!saved.deleted"),
    ("a deleted password copy hides the local password", "engine.rs", "!differs(&copy, &saved)", "saved.deleted || !differs(&copy, &saved)"),
    ("undoing a join loses the deletion it replaced", "engine.rs", "FROM before_join b WHERE items.id = ?", "FROM before_join b WHERE 0 AND items.id = ?"),
    ("joining gives a deleted item a new ID", "join.rs", "!stays_deleted(kind) && self.used.contains(own)", "false && !stays_deleted(kind) && self.used.contains(own)"),
    ("joining again replaces what someone did with the copy", "engine.rs", "lose(tx, session, mine, now)?;", "return Ok(false);"),
    ("a copy that is too large holds everything up", "engine.rs", "put_or_lose(tx, &self.session, &mine, self.now, true, true)?;", "put(tx, &self.session, &mine, true, true)?;"),
    ("a moment shows what came later", "history.rs", "filter(|(at, c)| *at <= moment && counts(&c.key))", "filter(|(_, c)| counts(&c.key))"),
    ("what was added since isn't shown", "history.rs", "found.extend(now.into_iter().map(|(key, now)| Difference { key, then: None, now }));", ""),
    ("a replaced store offers moments from before it", "history.rs", "filter(|(at, _)| *at > self.since)", "filter(|_| true)"),
    ("a deleted profile can be edited", "engine.rs", "            let now = self.corrected(now)?;\n            let new = self.version(key, now, how)?;\n            let tx = self.db.savepoint()?;\n            lose(&tx, &self.session, &new, now)?;\n            return Ok(tx.commit()?);\n", ""),
    ("an edit in a deleted profile is dropped", "engine.rs", "            lose(&tx, &self.session, &new, now)?;\n            return", "            return"),
    ("what joins a deleted profile is dropped", "engine.rs", "if self.is_closed(&key)? {\n                lost.push(mine);", "if self.is_closed(&key)? {"),
    ("what joining replaces is dropped", "engine.rs", "time = 0;\n                        lost.push(mine);", "time = 0;"),
    ("what a later full read replaces is dropped", "engine.rs", "Some(_) => lose(tx, &self.session, &mine, self.now),", "Some(_) => Ok(()),"),
    ("what was unsent in a deleted profile is dropped", "engine.rs", "                    lose(tx, &self.session, &mine, self.now)?;\n                }\n            }\n            self.deleted", "                    let _ = mine;\n                }\n            }\n            self.deleted"),
    ("a deleted profile comes back under its old ID", "engine.rs", "new.insert(key.clone(), new_id());", ""),
    ("what's in a space doesn't follow it when it comes back", "engine.rs", 'value["parent"] = json!(format!("space:{id}"));', "let _ = id;"),
    ("joining brings a deleted profile back", "join.rs", "used: account.iter().map(", "used: account.iter().filter(|c| !c.deleted).map("),
    ("two devices that join at once make two of everything", "join.rs", 'Key::new("joined", profile, &name)', 'Key::new("joined", profile, &format!("{name}{}", own.name))'),
    ("joining again makes another one", "join.rs", "(key == own || !self.own.contains(key))", "!self.own.contains(key)"),
    ("a link in a different folder reserves the same order", "join.rs", "(at.clone(), json!", "((), json!"),
    ("joining loses something over a place that nobody sees", "join.rs", '(value["parent"], value["profile"]) = (theirs["parent"].clone(), theirs["profile"].clone());', "let _ = theirs;"),
    ("what goes with a profile needs another question", "engine.rs", "json!(self.deleted_profiles()?).to_string()", 'String::from("[]")'),
    ("what is brought back isn't sent", "engine.rs", "match put(&tx, &self.session, &version, true, true)", "match put(&tx, &self.session, &version, false, true)"),
]

DECISIONS = [
    ("nobody is asked before a lot is deleted", "engine.rs", "Ok(counts.iter().any(many).then_some(", "Ok(counts.iter().any(|d| many(d) && false).then_some("),
    ("only a large collection needs a question", "engine.rs", "if d.left > 0 => 5,", "if d.left > 0 => 20,"),
    ("the last ones of a small collection need no question", "engine.rs", '"space" | "profile" => 2,', '"space" | "profile" => 5,'),
    ("a yes counts for everything", "engine.rs", "days(&kind) == 0 && !self.confirmed.contains(&deletion)", "days(&kind) == 0 && self.confirmed.is_empty()"),
    ("the question only names one kind", "engine.rs", "Ok(counts.iter().any(many).then_some(Question { counts, deletions }))", "Ok(counts.iter().any(many).then_some(Question { counts: counts.into_iter().take(1).collect(), deletions }))"),
    ("a deleted profile needs a question for each thing in it", "engine.rs", "ifnull(home, profile) NOT IN", "profile NOT IN"),
    ("what moved to the first profile needs no question", "engine.rs", "if self.is_deleted_profile(&profile)? { None } else { Some(profile) }", "Some(profile)"),
    ("an older app asks about what it can't send", "engine.rs", "WHERE gone AND {TO_SEND} AND", "WHERE gone AND waiting AND"),
    ("a new store has changes that nobody agreed to", "engine.rs", "all.sort_by(|a, b| a.key.cmp(&b.key));", 'let own = self.select("waiting", []).unwrap_or_default();\n        all.retain(|c| own.iter().all(|o| o.key != c.key));\n        all.extend(own);'),
    ("a backup that can't be read stops sync", "engine.rs", "if contents.is_empty() && !whole.records.is_empty() {", "if false {"),
    ("a new store lacks what a newer app wrote", "engine.rs", "key).ok()).collect();\n        all.sort_by", "key).ok()).filter(|c| c.format <= self.format).collect();\n        all.sort_by"),
    ("a no isn't followed by a full read", "engine.rs", 'set(&tx, "read everything", true)?;\n        Ok(tx.commit()?)\n    }\n\n    fn tidy', 'Ok(tx.commit()?)\n    }\n\n    fn tidy'),
    ("a no leaves out what went with a profile", "engine.rs", "WHERE (profile = ?1 OR home = ?1) AND gone AND waiting", "WHERE (profile = ?1 OR home = ?1) AND NOT gone AND waiting"),
    ("a late no is about what was deleted again", "engine.rs", "id = ? AND time = ? AND gone AND waiting RETURNING", "id = ? AND ? > 0 AND gone AND waiting RETURNING"),
    ("what's no longer shared is still sent", "engine.rs", "for key in have.iter().filter(|k| !self.choice.wants(k)) {", "for key in have.iter().filter(|_| false) {"),
    ("what's shared again never arrives", "engine.rs", 'set(&tx, "choice", new)?;\n        set(&tx, "read everything", true)?;', 'set(&tx, "choice", new)?;'),
    ("moving a folder out of a circle leaves the rest of it elsewhere", "engine.rs", "(arrived || in_itself)", "arrived"),
    ("another version's database is used as it is", "engine.rs", "if layout != LAYOUT && !tables.is_empty() {", "if false && !tables.is_empty() {"),
    ("another account's database is emptied", "engine.rs", "if account.is_some_and(|a| a != session.account.0) {", "if account.is_some_and(|_| false) {"),
]

BRIDGE = "chromium/src/bridge.rs"
PROCESSOR = "chromium/tests/browsers.rs"
RECORDED = [
    ("a catalog deletion takes links the browser never removed", BRIDGE, "if removed.contains(item) {", "if true {"),
    ("an offline move leaves links behind on deletion", BRIDGE, "removed.insert(self.item_name(engine, id)?);", ""),
    ("a catalog deletion misses renamed links", BRIDGE, "removed.insert(row.name);", "removed.insert(id.clone());"),
    ("a later batch cannot question the last delivery", BRIDGE, "e.version >= number) {", "e.version >= number) { engine.db().execute(\"DELETE FROM app_delivery WHERE profile = ?\", [profile])?;"),
    ("a new copy uses its old name after a rejoin", BRIDGE, "entity.version != -1 || k.digest.as_deref().is_some_and(|d| d != GONE)", "entity.version != -1 || k.digest.as_deref() != Some(GONE)"),
    ("joining under the original name leaves a stale name", BRIDGE, "DELETE FROM app_renamed WHERE local = ?", "DELETE FROM app_renamed WHERE local = ? AND 0"),
    ("an unsent change takes the incoming version", PROCESSOR,
     "if old.changes > old.sent {", "if old.changes > old.sent { part.entries.get_mut(&e.hash).unwrap().version = e.version;"),
    ("a type marker proves every entry was stored", BRIDGE,
     "SELECT digest, time FROM app_bases WHERE profile = ? AND part = ? AND local = ? AND version = ?",
     "SELECT digest, time FROM app_bases WHERE profile = ? AND part = ? AND local = ? AND version >= ? ORDER BY version DESC LIMIT 1"),
    ("the commit time replaces the edit time", PROCESSOR, "time: e.time, deleted:", "time: i64::MAX, deleted:"),
    ("a restarted processor forgets the deletion of an unconfirmed creation", PROCESSOR,
     "t == Type::Bookmarks && e.version == -1 && !e.bookmark_started",
     "e.version == -1 && !e.bookmark_started && e.requested == e.sent"),
    ("a restored database goes on with numbers it never gave", BRIDGE, "complete && Some(*n) <= told && joined", "complete && joined"),
    ("a restored database compares with what it knew of the account", BRIDGE, "engine.read_everything()?; // what", "// what"),
    ("an edit right after joining loses to what was joined", BRIDGE, "mine.version, &mine.digest, *time)?;", "mine.version, &mine.digest, 0 * *time)?;"),
    ("what was joined gets the time of the next sync", "client/src/engine.rs", "let time = mine.time.max(", "let time = self.now.max("),
    ("the time of a form is when it was written down", BRIDGE, ".filter(|_| t == Type::Forms)", ".filter(|_| false)"),
    ("a failed commit is never offered again", PROCESSOR, "part.disconnect(t, false); // OnCommitCompleted without", "// OnCommitCompleted without"),
    ("what waits for its space while joining is dropped", BRIDGE,
     "later.extend(items.iter().filter(|(_, item)| waits.contains(&item.id))", "later.extend(items.iter().filter(|(_, item)| false && waits.contains(&item.id))"),
    ("a missing source keeps the older target base", BRIDGE, "params![to, row.hash, row.target]", "params![to, row.hash, row.target + 1]"),
    ("a nested move skips the unchanged folder connecting two updates", BRIDGE, "next = skipped.remove(&item.parent);", "next = None;"),
    ("a bookmark disappears until the space it was moved to is here", BRIDGE, "                    waits.push(place);\n", ""),
    ("the ID of a deleted space is used again", BRIDGE, 'while engine.get(&Key::new(part, "", &name))?', 'while false && engine.get(&Key::new(part, "", &name))?'),
    ("one record twice in a profile", BRIDGE, "spare.push(row);", "drop(row);"),
    ("a space's folder is gone", BRIDGE, "&& !self.has_folder(engine, profile, space)?", "&& false"),
    ("bookmarks don't wait for spaces", BRIDGE, "t == Type::Bookmarks && !spaces()?", "false"),
    ("spaces from a previous run count", BRIDGE, "Ok(started && self.joined(engine,", "Ok((started || t == Type::Spaces) && self.joined(engine,"),
    ("a move doesn't wake the bookmarks", BRIDGE, "Ok(self.places(engine)?.is_some_and(|now| now != *before))", "Ok(false)"),
    ("joining skips the next download", "client/src/engine.rs", "UPDATE items SET time = 0 WHERE id = ?", "UPDATE items SET time = time WHERE id = ?"),
    ("a profile doesn't get what another one here had", BRIDGE, "engine.arrive_again(kind, shared)?;", "let _ = kind;"),
    ("bookmarks wait for the last profile to go", BRIDGE, "&& self.places(engine)?.is_some()", "&& !no_profile(engine)? && self.places(engine)?.is_some()"),
    ("what names a lost one doesn't follow it", BRIDGE, "self.wait_for_lost(engine, profile, &shared, t)?;", ""),
    ("joining again takes things from where the space is", BRIDGE, " && !is_elsewhere(&homes, n, &shared)", ""),
    ("bookmarks join before the spaces", BRIDGE, 'return Err(Error::Broken("join the spaces first"));', "{}"),
    ("something too large holds up everything of its kind", BRIDGE, "if saved != Err(Error::TooLarge) {", "if true {"),
    ("something too large holds up joining", "client/src/engine.rs", "names[*i].1 = None;", "return Err(Error::TooLarge);"),
    ("what's too large has its record as the next base", BRIDGE, "remember(engine.db(), profile, t.part(), &entity.hash, number, before, time)?;", "let _ = (before, time);"),
    ("what's too large is dropped when another device changes it", "client/src/engine.rs",
     "tx.commit()?;\n            return Err(Error::TooLarge);", "return Err(Error::TooLarge);"),
    ("a deleted duplicate takes the remaining address with it", BRIDGE, "if paired && swap.is_none()", "if false && paired && swap.is_none()"),
    ("a deleted duplicate hides a live third address", BRIDGE, "continue; // prefer a live duplicate", "if swap.is_some() { break; } else { continue; }"),
    ("a deleted duplicate brings back an address the person removed", BRIDGE, "twin.name < known.name && twin.called", "twin.called"),
    ("a deleted duplicate blocks a deletion in ordinary GUID order", BRIDGE, " && twin.called > known.called", ""),
    ("a deleted duplicate is inferred from a different address", BRIDGE, " && twin.digest == known.digest", ""),
    ("a deleted duplicate check loses an unseen address edit", BRIDGE, "!paired && seen(part, other)", "seen(part, other)"),
    ("each browser keeps another one of two equal addresses", BRIDGE, "if t == Type::Addresses && let Some((twin, stays))", "if false && let Some((twin, stays))"),
    ("an address whose ID is in use isn't shown", BRIDGE, "known.is_none() && self.known(engine, profile, part, &t.hash(&name))?", "false && self.known(engine, profile, part, &t.hash(&name))?"),
    ("a card that comes before its address never gets it", BRIDGE, "self.set_other(engine, profile, t, &record, named)?;\n", ""),
    ("a card isn't given again when its address comes", BRIDGE, "if here.digest.is_some_and(|d| d != types::marks(engine, &types::core(t, &value))) {", "if false {"),
    ("a card names its address as the browser does", BRIDGE, "value[field] = json!(known.name);", "_ = known;"),
    ("a card gets the account's name of its address", BRIDGE, "here.map(|k| k.called)", "here.map(|_| named.to_string())"),
    ("an address that has no name yet is forgotten", BRIDGE, "edit[field] = record[field].clone();", "edit[field] = record[field].clone();\n            other = None;"),
    ("an address that waits outlives the account's", BRIDGE, "                *waits = None;\n", ""),
    ("a card loses an address that was there twice", BRIDGE, 'self.set_other(engine, profile, Type::Payments, &card, json!({"address": stays}))?;', "_ = &stays;"),
    ("an address that's gone stays with its card", BRIDGE, "self.by_name(engine, profile, to.part(), named)?.filter(|k| k.digest.as_deref() != Some(GONE))", "self.by_name(engine, profile, to.part(), named)?"),
    ("a card names an address that's gone", BRIDGE, "if let Some(known) = known.filter(|k| k.digest.as_deref() != Some(GONE))\n", "if let Some(known) = known\n"),
    ("the default engine isn't set when its engine comes", BRIDGE, "if give && types::write(t, &name, &value).is_some() {", "if give && t != Type::Preferences && types::write(t, &name, &value).is_some() {"),
    ("the default engine is looked for again and again", BRIDGE, "if give && types::write(t, &name, &value).is_some() {", "if give {"),
    ("a default names a local engine with no record", BRIDGE, "if to == Type::SearchEngines && is_built_in(&local)", "if to == Type::SearchEngines"),
    ("restarting forgets the engine named by the default", BRIDGE, "names.retain(|n| default != **n);", "let _ = default;"),
    ("a built-in default engine needs a record", BRIDGE, ".or_else(|| Some(named.to_string()).filter(|n| is_built_in(n)))", ""),
    ("a built-in engine gets another name", "client/src/join.rs", ' && !(o.0.kind == "search" && is_built_in(&o.0.name))', ""),
    ("a device that joins brings back a built-in engine", "client/src/engine.rs", ' || key.kind == "search" && is_built_in(&key.name)', ""),
    ("a device that joins keeps a built-in engine that was removed", BRIDGE, "if contents.is_none() {", "if contents.is_none() || t == Type::SearchEngines && is_built_in(&name) {"),
    ("an address put in later hides an earlier edit", BRIDGE, "AND part = ?3 AND time = ?4 AND", "AND part = ?3 AND time = ?4 AND 0 AND"),
    ("another billing address makes another card", "client/src/join.rs", '            "address" => kind == "card",\n', ""),
    ("an address is compared with one that goes with it", BRIDGE, "entities.extend(new_addresses);", "entities.splice(..0, new_addresses);"),
    ("a form entry goes back and forth", BRIDGE, 'if t == Type::Forms && stored["used"].as_i64() < value["used"].as_i64() {', "if false {"),
    ("merging a form entry is a use", BRIDGE, "if t == Type::Forms && let Some(old)", "if false && let Some(old)"),
    ("what Chromium left out is not given again", BRIDGE, "self.doubt_last_updates(engine, profile, &entities)?;", ""),
    ("a restart forgets which bookmarks came last", BRIDGE, "self.tell(engine, profile, part, stored)?;", 'self.tell(engine, profile, part, stored)?; if t == Type::Bookmarks { engine.db().execute("DELETE FROM app_delivery WHERE profile = ?", [profile])?; }'),
    ("every change here has the last bookmarks given again", BRIDGE, "if entities.iter().all(|e| e.version >= number) {", "if false {"),
    ("a copied password has another name each time", "client/src/join.rs", 'let id = Key::new("copy", &mine.key.profile, &name.join("\\n")).id(master);',
     "let _ = (&name, master);\n    let id: Bytes<16> = Bytes(crate::crypto::random());"),
    ("when a password was added makes it another one", "client/src/join.rs", '"added" | "favicon" | "order" => true,', '"favicon" | "order" => true,'),
    ("how often an address was used makes it another one", "client/src/join.rs", '_ => name.starts_with("x-"),', "_ => false,"),
    ("a password that doesn't repeat its name is another one", "client/src/join.rs", '=> kind == "password",', '=> false && kind == "password",'),
    ("a change whose base is gone replaces the account's", "client/src/engine.rs", "guess && !c.deleted || ", "guess && false || "),
    ("confirmations may precede the media flush", "client/src/engine.rs", "PRAGMA fullfsync = ON;", ""),
    ("a future recorder time can win for days", "client/src/engine.rs", "edited.min(now)", "edited"),
    ("an old recording replaces a newer record", "client/src/engine.rs",
     "!wins(&new.key.kind, (new.deleted, time), c)", "time == c.time"),
    ("a recorded deletion wins a tie", "client/src/engine.rs",
     "!wins(&new.key.kind, (new.deleted, time), c)", "time < c.time"),
    ("a lost edit is forgotten", "client/src/engine.rs",
     "if closed || old.as_ref().is_none_or(|c| c.value != new.value) {", "if false {"),
    ("an advanced marker retires the base of an unsent edit", BRIDGE, "named.entry(entity.hash.clone()).or_insert(entity.version);", ""),
    ("every version stays forever", BRIDGE, "self.forget_bases(engine, profile, t, number, &named)?;", "let _ = (number, named);"),
    ("what is gone stays forever", BRIDGE, "OR NOT EXISTS (SELECT 1 FROM app_shown", "OR 0 AND NOT EXISTS (SELECT 1 FROM app_shown"),
    ("a crash hides a recorded address edit", BRIDGE, "let (before, mut replaces) = base(",
     "if !entity.deleted && known.as_ref().is_some_and(|k| k.digest.is_none()) { return Ok(()); } let (before, mut replaces) = base("),
    ("a crash hides a recorded bookmark edit", BRIDGE, "let known = self.known(engine, profile, part, &entity.hash)?;",
     "let known = self.known(engine, profile, part, &entity.hash)?; if !entity.deleted && known.as_ref().is_some_and(|k| k.digest.is_none()) { continue; }"),
    ("a visit replaces one that another device had at the same time", BRIDGE, "row.name))?.and_then(|c| c.value).is_some_and(|v| v[\"device\"].as_str().is_some_and(|d| d != device))",
     "row.name))?.and_then(|c| c.value).is_some_and(|_| false)"),
    ("a visit from another device replaces one here", BRIDGE, 'is_some_and(|v| v["device"] != origin),', "is_some_and(|_| false),"),
    ("the old title of another device's visit replaces its record", BRIDGE, "if !existing_visit && edit", "if edit"),
    ("earlier history is offered before the account was read", BRIDGE,
     'if engine.must_read_everything(now)? {\n            return Err(Error::Broken("finish syncing first"));', "if false {"),
    ("a visit deleted just before it's sent comes back", BRIDGE, "visits.retain(|e| e.deleted || !visit_deleted(", "visits.retain(|e| true || e.deleted || !visit_deleted("),
    ("deleting a page within some time deletes all its visits", "client/src/record.rs", "is_some_and(|(from, to)| (from..=to).contains(&at)),\n        }", "is_none_or(|(from, to)| v[\"url\"].is_string() || (from..=to).contains(&at)),\n        }"),
    ("fields of the old value stay in a setting", "client/src/engine.rs", "Some(value) if whole => Change::Value(value),", "Some(value) if whole && false => Change::Value(value),"),
    ("a setting goes into the file of protected ones too", "chromium/src/types.rs", "Type::ProtectedPreferences => own::is_protected(key),", "Type::ProtectedPreferences => true,"),
    ("a protected setting goes into both files", "chromium/src/types.rs", "Type::Preferences => !own::is_protected(key),", "Type::Preferences => true,"),
    ("what the version before couldn't use never arrives", BRIDGE, "engine.arrive_again(kind, &profile.name)?;", "let _ = (kind, &profile);"),
    ("anyone with the file can try out passwords", "chromium/src/types.rs", '&engine.digest(&["mark", &STANDARD_NO_PAD.encode(digest(value))])', "&(engine, digest(value)).1"),
    ("a visit here is from the device that Chromium calls it", BRIDGE, "self.before(), cache_guid(engine)];", "self.before()];"),
]

ARCHIVE = "chromium/src/archived.rs"
ARCHIVED = [
    ("a deletion has the time it was made", ARCHIVE, "writes.push((id, None, r.time, 0));", "writes.push((id, None, r.time, now));"),
    ("a tab brought back elsewhere stays archived here", ARCHIVE, "Some(r) if r.deleted && !again => changes.remove.push(gone),", "Some(r) if r.deleted && !again => {}"),
    ("an old list brings a deleted tab back", ARCHIVE, "page.archived > r.time + AGAIN && page.archived <= server", "r.deleted"),
    ("the same tab archived again stays deleted", ARCHIVE, "page.archived > r.time + AGAIN && page.archived <= server", "false"),
    ("a clock that is ahead sends everything twice", ARCHIVE, "page.archived > r.time + AGAIN && page.archived <= server", "page.archived > r.time"),
    ("a tab that never arrived counts as removed", ARCHIVE, "is_cleared(r) || !fresh.contains(id)", "true"),
    ("a removed tab arrives again", ARCHIVE, "is_cleared(r) || !fresh.contains(id)", "is_cleared(r)"),
    ("what arrived is never confirmed", ARCHIVE, "engine.applied(&arrived)?;", "drop(arrived);"),
    ("a cleared page arrives", ARCHIVE, "is_cleared(r) || !fresh.contains(id)", "!fresh.contains(id)"),
    ("a cleared page is sent", ARCHIVE, "Some(own) if is_cleared(&own) => changes.remove.push(gone),", ""),
    ("a cleared page stays here", ARCHIVE, "Some(r) if !r.deleted && is_cleared(r) => {", "Some(r) if false && is_cleared(r) => {"),
    ("a tab of an unknown space loses its space", ARCHIVE, "bridge.local(engine, \"space\", shared)", "Ok(Some(bridge.local(engine, \"space\", shared)?.unwrap_or_default()))"),
    ("a tab of a deleted space never arrives", ARCHIVE, "is_some_and(|c| c.deleted) {", "is_some_and(|_| false) {"),
    ("a pop-up's address leaves the device", ARCHIVE, 'page["popup"] != true && shareable(url)', "shareable(url)"),
    ("an address with a password leaves the device", ARCHIVE, 'page["popup"] != true && shareable(url)', 'page["popup"] != true'),
    ("a Split View arrives as single tabs", ARCHIVE, 'value["with"] = json!(group);', "let _ = group;"),
    ("the pages of a Split View change places", ARCHIVE, 'value["place"] = json!(place);', 'value["place"] = json!(9 - place);'),
    ("the list is compared before the account was read", ARCHIVE, "if engine.must_read_everything(now)? {\n        changes", "if false {\n        changes"),
]

GROUPS = {"archived": ARCHIVED, "cookies": COOKIES, "random": ENGINE, "orders": ORDERS, "history": HISTORY, "decisions": DECISIONS, "live": LIVE, "resume": RESUME, "recorded": RECORDED}

CHROMIUM = ("recorded", "archived")  # Tests of sync/chromium instead of sync/client.

ROOT = Path(__file__).resolve().parents[3]
PARTS = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "src", "tests", "examples"]

# Test binaries with long histories. Don't skip any of the other tests in those binaries.
HISTORIES = {
    "cookies": ["random_cookie_histories", "random_listener_histories"],
    "random": ["random_histories"],
    "history": ["every_moment_can_be_brought_back"],
    "decisions": ["decisions_hold"],
    "live": ["devices_left_alone_agree"],
    "resume": ["pieces_give_the_same_as_one_read", "a_cut_at_any_page_changes_nothing", "a_read_that_misses_something_loses_nothing"],
    "browsers": ["browsers_agree"],
    "archived": ["random_archives"],
}


def source(group, file):
    return "sync/" + (file if group in CHROMIUM else "client/src/" + file)


def binaries(group):
    return {"recorded": ["browsers"], "decisions": ["choices", "decisions"],
            "history": ["--lib", "history"]}.get(group, [group])


def tests_changed(group, paths):
    if group == "archived":
        return bool(paths & {"sync/chromium/tests/archived.rs", "sync/client/tests/common/memory.rs"})
    if group == "recorded":
        return any(p.startswith(("sync/chromium/tests/browsers/", "sync/chromium/tests/browsers.rs",
                                 "sync/client/tests/common/memory.rs")) for p in paths)
    if any(p.startswith("sync/client/tests/common/") for p in paths):
        return True
    if group == "history":  # Also runs the client's inline unit tests.
        for p in paths:
            if p.startswith("sync/client/src/") and (not (ROOT / p).exists() or "#[test]" in (ROOT / p).read_text()):
                return True
    return any(f"sync/client/tests/{name}.rs" in paths or any(p.startswith(f"sync/client/tests/{name}/") for p in paths)
               for name in binaries(group))


def changed(since):
    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True)

    commit = git("rev-parse", "--verify", "--end-of-options", since + "^{commit}").strip()
    paths = set(git("diff", "--no-renames", "--name-only", "-z", commit, "--", "sync").split("\0"))
    groups = {group for group in GROUPS if tests_changed(group, paths)}
    # Read old definitions as text. Never run code from the supplied revision.
    script = "sync/client/tests/break_rules.py"
    names = set()
    if script in paths:
        old = git("show", f"{commit}:{script}") if git("ls-tree", commit, script) else ""
        current = (ROOT / script).read_text()
        for node in ast.walk(ast.parse(current)):
            if isinstance(node, ast.Tuple) and len(node.elts) == 4 and isinstance(node.elts[0], ast.Constant):
                if ast.get_source_segment(current, node) not in old:
                    names.add(node.elts[0].value)
    return lambda group, rule: group in groups or source(group, rule[1]) in paths or rule[0] in names


def snapshot(folder):
    config = Path("sync/.cargo/config.toml")
    if (ROOT / config).is_file():
        (folder / config).parent.mkdir(parents=True)
        shutil.copyfile(ROOT / config, folder / config)
    for name in ("client", "chromium"):
        for part in PARTS:
            path = Path("sync", name, part)
            if (ROOT / path).is_dir():
                shutil.copytree(ROOT / path, folder / path)
            elif (ROOT / path).exists():
                (folder / path).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / path, folder / path)
    shutil.copyfile(ROOT / "TANGENT_VERSION", folder / "TANGENT_VERSION")


# Some Rust tests launch their own threads even with --test-threads=1.
class Budget:
    def __init__(self, jobs):
        self.free = self.jobs = jobs
        self.ready = threading.Condition()

    @contextmanager
    def reserve(self, count):
        # Flexible Rust drivers can use whatever is free without holding up
        # the queue until the entire machine is idle.
        with self.ready:
            self.ready.wait_for(lambda: self.free >= (count or 1))
            if count is None:
                count = self.free
            self.free -= count
        try:
            yield count
        finally:
            with self.ready:
                self.free += count
                self.ready.notify_all()


def compile_tests(group, cwd, env):
    command = ["cargo", "test", "--release", "--no-run", "--message-format=json"]
    for name in binaries(group):
        command += ["--lib"] if name == "--lib" else ["--test", name]
    result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True, timeout=600)
    targets = {}
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if event.get("executable") and event["profile"]["test"]:
            target = event["target"]
            targets["--lib" if "lib" in target["kind"] else target["name"]] = event["executable"]
        if event["reason"] == "compiler-message" and event["message"]["level"] == "error":
            raise RuntimeError(event["message"]["message"])
    if result.returncode or targets.keys() != set(binaries(group)):
        raise RuntimeError("build failed: " + result.stderr[-400:])
    return targets


def check(group, cwd, env, budget, control):
    with budget.reserve(1) as jobs:
        targets = compile_tests(group, cwd, {**env, "JOBS": str(jobs)})
    runs = {"recorded": 300, "archived": 300, "live": 3}.get(group, 3000)

    def run(name, flags, count, parallel=False, harness=1):
        slots = harness
        if parallel:
            slots = None
            # Older archives ignore JOBS. Reserve the full fixed count or refuse.
            if '"JOBS"' not in (cwd / "tests" / (name + ".rs")).read_text():
                slots = 4 if name == "browsers" else 6
                if slots > budget.jobs:
                    raise RuntimeError(f"this version of {name} needs --jobs {slots} or more")
        extra = {"live": ["--ignored"], "--lib": ["--skip", "vectors"]}.get(name, [])
        command = [targets[name], f"--test-threads={harness}", *extra, *flags]
        with budget.reserve(slots) as jobs:
            settings = {**env, "RUNS": str(count), "JOBS": str(jobs)}
            result = subprocess.run(command, cwd=cwd, env=settings, capture_output=True, text=True, timeout=600)
        if result.returncode:
            if "test result: FAILED" in result.stdout:
                for line in result.stdout.splitlines():
                    if line.startswith("test ") and line.endswith(" ... FAILED"):
                        return line.removeprefix("test ").removesuffix(" ... FAILED")
            raise RuntimeError("no failing test: " + (result.stdout + result.stderr)[-300:])
        if "test result: ok." not in result.stdout or "test result: ok. 0 passed" in result.stdout:
            raise RuntimeError(f"no tests ran in {name} {flags}")
        return None

    for name in binaries(group):
        if name == "orders":
            if failed := run(name, [], runs, parallel=True):
                return "orders " + failed
            continue
        if control and name == "cookies":
            # Two independent single-threaded history tests dominate this control.
            return run(name, [], runs, harness=min(2, budget.jobs))
        skip = [arg for test in HISTORIES.get(name, []) for arg in ("--skip", test)]
        # The 180-cookie upload costs more than all the other direct tests together.
        upload = "a_sign_in_is_never_seen_without_its_cookies"
        if name == "cookies":
            skip += ["--skip", upload]
        if failed := run(name, ["--exact", *skip] if skip else [], runs):
            return "direct " + failed
        if name == "cookies" and (failed := run(name, ["--exact", upload], runs)):
            return "direct " + failed

    # Most breaks found by histories show up in the first few seeds. Always
    # cover the original range before declaring a survivor or a clean control.
    for name in binaries(group):
        counts = [runs] if control else [n for n in (32, 384) if n < runs] + [runs]
        for count in counts:
            for test in HISTORIES.get(name, []):
                if failed := run(name, ["--exact", test], count, parallel=name in ("decisions", "browsers")):
                    return "random " + failed
    return None


local = threading.local()


def replacements(rule):
    _, _, code, broken = rule
    return [(code, broken)] if isinstance(code, str) else zip(code, broken, strict=True)


def verdict(root, budget, group, rule):
    if not hasattr(local, "folder"):
        local.folder = root / threading.current_thread().name
        shutil.copytree(root / "clean", local.folder)
    folder = local.folder
    cwd = folder / "sync" / ("chromium" if group in CHROMIUM else "client")
    env = {**os.environ, "CARGO_TARGET_DIR": str(folder / "target"), "CARGO_BUILD_JOBS": "1",
           "CARGO_INCREMENTAL": "1", "SERVER": str(ROOT / "sync/server")}
    for key in ("SEED", "SYNC_SERVER", "FOR", "MIN_RUNS"):
        env.pop(key, None)
    if rule:
        path = folder / source(group, rule[1])
        original = changed_text = path.read_text()
        for code, broken in replacements(rule):
            changed_text = changed_text.replace(code, broken)
        path.write_text(changed_text)
    try:
        return check(group, cwd, env, budget, rule is None)
    finally:
        if rule:
            path.write_text(original)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--since", metavar="COMMIT")
    parser.add_argument("--jobs", type=int, choices=range(1, 9), default=3)
    parser.add_argument("filters", nargs="*")
    args = parser.parse_args()
    # Short runs cover a prefix of the control. SEED would select a single
    # history in some groups and omit the browser regression seeds in another.
    seed = os.environ.get("START_SEED", "0")
    if not seed.isascii() or not seed.isdecimal() or int(seed) > 2**64 - 3001:
        parser.error("START_SEED must start a valid range of 3000 unsigned 64-bit seeds")
    os.environ.update(START_SEED=seed, JOBS="1")
    print(f"START_SEED={seed} jobs={args.jobs}", flush=True)
    filters = ["recorded" if a == "browsers" else a for a in args.filters]
    groups = [a for a in filters if a in GROUPS] or GROUPS
    some = [a for a in filters if a not in GROUPS]
    include = changed(args.since) if args.since else lambda group, rule: True
    selected = {g: [r for r in GROUPS[g] if (not some or any(s in r[0] for s in some)) and include(g, r)]
                for g in groups}
    budget = Budget(args.jobs)
    bad = []
    with tempfile.TemporaryDirectory(prefix="sync-rules-") as tmp, ThreadPoolExecutor(args.jobs) as pool:
        root = Path(tmp)
        snapshot(root / "clean")
        pending = {}

        def submit(group, rule):
            pending[pool.submit(verdict, root, budget, group, rule)] = group, rule

        def error(message):
            print("BAD " + message, flush=True)
            bad.append(message)

        for group, rules in selected.items():
            if rules:
                submit(group, None)
        while pending:
            done, _ = wait(pending, return_when=FIRST_COMPLETED)
            for future in done:
                group, rule = pending.pop(future)
                name = rule[0] if rule else group + " control"
                try:
                    failure = future.result()
                except (RuntimeError, subprocess.TimeoutExpired, OSError, ValueError) as exc:
                    error(f"{name}: {exc}")
                    continue
                if rule:
                    if failure:
                        print(f"ok  {name}: {failure}", flush=True)
                    else:
                        error(f"{name}: NOBODY NOTICED")
                elif failure:
                    error(f"{name} failed without breaking anything: {failure}")
                else:
                    print(f"ok  {name}", flush=True)
                    for item in selected[group]:
                        path = root / "clean" / source(group, item[1])
                        text = path.read_text() if path.is_file() else ""
                        if any(text.count(code) != 1 for code, _ in replacements(item)):
                            error(f"{item[0]}: its code changed, so update this list")
                        else:
                            submit(group, item)

    if bad:
        sys.exit("Failed checks:\n" + "\n".join(bad))
    print(f"{sum(map(len, selected.values()))} rules noticed")


if __name__ == "__main__":
    main()
