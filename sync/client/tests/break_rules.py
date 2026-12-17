#!/usr/bin/env python3
"""Breaks one rule at a time in a copy of this crate, and checks that the random tests notice.
`browsers` does that for what's between this crate and the browser.

    tests/break_rules.py [cookies|random|orders|history|decisions|live|browsers]
    tests/break_rules.py "wins a tie"    only the rules with that in their name

`sync/check.sh long` runs it. If a rule's code changed, change its line here too.
"""
import filecmp
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

# What breaks, the file, the code, and the broken code.
EVENTS = "cookies/events.rs"
COOKIES = [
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
    ('clearing cookies signs out everywhere', 'cookies.rs', 'return self.leave(Vec::new(), site, now);', 'return self.signed_out(site, now);'),
    ('cleared cookies come back with a sign-in that is arriving', 'cookies.rs', 'if cookies.is_empty() && !removed.is_empty() {', 'if cookies.is_empty() && !removed.is_empty() && !self.site(site)?.switching {'),
    ('cookies keep one shared ID', 'cookies.rs', 'let id = new_id();', 'let id = String::from("1");'),
    ('a late report ends a newer switch', 'cookies.rs', ' AND site = ? AND sign_in IS ?"', ' AND site = ? AND (sign_in IS ? OR 1)"'),
    ('a lost cookie counts as deleted', 'cookies.rs', 'if removed.contains(&key) {', 'if removed.contains(&key) || true {'),
    ('cookies of a site that is not shared any more are sent', 'engine.rs', 'unwanted.push(id);', 'if false { unwanted.push(id); }'),
    ('the sign-in of a site that was not shared for a while is kept', 'engine.rs', 'for site in sites.iter().filter(|s| !self.choice.wants(s)) {', 'for site in sites.iter().filter(|_| false) {'),
    ('sign-in goes out before its cookies', 'cookies.rs', 'edits.push((Key::new(kind, self.profile, site), json!({"id": id})));', 'edits.insert(0, (Key::new(kind, self.profile, site), json!({"id": id})));'),
]
ENGINE = [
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
    ('full read never repeated for a new store', 'engine.rs', 'Err(Error::StoreChanged) => self.read_everything().map(|_| Progress::More),', 'Err(Error::StoreChanged) => Ok(Progress::More),'),
    ('edit time can go back', 'engine.rs', 'let time = now.max(old.as_ref().map_or(1, |c| c.time + 1));', 'let time = now.max(1);'),
    ('unreadable records are trusted', 'engine.rs', '            tx.execute("UPDATE items SET waiting = 1 WHERE id = ?", [record.id.0])?;\n            return Ok(());\n        };', '            return Ok(());\n        };'),
    ('key change drops unknown kinds', 'engine.rs', 'key).ok()).collect();\n        all.sort_by', 'key).ok()).filter(|c| self.choice.wants(&c.key)).collect();\n        all.sort_by'),
    ('what cannot be read here stays', 'engine.rs', 'drop_unreadable(&tx, &self.session)?;', ''),
    ('what cannot be read here is sent', 'engine.rs', "self.unseal(&id, &kind, sealed.clone())?; // what can't be read here can't be read anywhere", ''),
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

LIVE = [
    ("a dead connection isn't noticed", "live.rs", "if open.asked || open.since.is_none() {", "if open.since.is_none() {"),
    ("a closed socket isn't opened again", "live.rs", "FromSocket::Closed => self.lost_socket(),", "FromSocket::Closed => self.due = None,"),
    ("what was uploaded while the socket opened is missed", "live.rs", "self.sync_within(Duration::ZERO); // for what", "// for what"),
    ("a gap in the socket's messages is ignored", "live.rs", "_ => self.sync_within(Duration::ZERO),\n                    },", "_ => {}\n                    },"),
    ("no wait after a failure", "live.rs", "self.not_before = Some(Instant::now() + wait);\n                return self.sync_within(wait);", "return self.sync_within(Duration::ZERO);"),
    ("no new try after a failure", "live.rs", "return self.sync_within(wait);", "return;"),
    ("each change is sent by itself", "live.rs", "if when == When::AtOnce { self.pace.at_once }", "if when == When::AtOnce { Duration::ZERO }"),
    ("history is sent at once", "live.rs", "else { self.pace.soon }", "else { self.pace.at_once }"),
    ("something urgent waits with the history", "live.rs", "self.due.map_or(at, |d| d.min(at))", "self.due.unwrap_or(at)"),
    ("quitting forgets the last change", "live.rs", "while !self.signed_out && self.engine", "while false && self.engine"),
    ("quitting waits for a server that hangs", "live.rs", "answer.recv_timeout(end.saturating_duration_since(Instant::now())).ok()", "answer.recv().ok()"),
    ("a call starts after the stop", "live.rs", "if gate.over() { Err(NoAnswer) } else { host.call", "if false { Err(NoAnswer) } else { host.call"),
    ("a socket opens after the stop", "live.rs", "if self.socket.is_none() && !self.net.gate.over() {", "if self.socket.is_none() {"),
    ("keeps calling after it was signed out", "live.rs", "(self.signed_out, self.socket) = (true, None);", "self.socket = None;"),
    ("a stopped version keeps its socket", "live.rs", "self.socket = None;\n                self.set_state(State::Stopped);", "self.set_state(State::Stopped);"),
    ("a stopped version keeps calling", "live.rs", "self.not_before = Some(Instant::now() + self.pace.look);\n                return self.sync_within(self.pace.look);", "return self.sync_within(self.pace.retry);"),
]

HISTORY = [
    ("joining again replaces what someone did with the copy", "engine.rs", "Some(_) => lose(tx, &self.session, &mine, self.now)?,",
     "Some(_) => put(tx, &self.session, &mine, true, true)?,"),
    ("a copy that is too large holds everything up", "engine.rs", "put_or_lose(tx, &self.session, &mine, self.now, true, true)?;", "put(tx, &self.session, &mine, true, true)?;"),
    ("a moment shows what came later", "history.rs", "filter(|(at, c)| *at <= moment && counts(&c.key))", "filter(|(_, c)| counts(&c.key))"),
    ("what was added since isn't shown", "history.rs", "found.extend(now.into_iter().map(|(key, now)| Difference { key, then: None, now }));", ""),
    ("a replaced store offers moments from before it", "history.rs", "filter(|(at, _)| *at > self.since)", "filter(|_| true)"),
    ("a deleted profile can be edited", "engine.rs", "            let now = self.corrected(now)?;\n            let new = self.version(key, now, how)?;\n            let tx = self.db.transaction()?;\n            lose(&tx, &self.session, &new, now)?;\n            return Ok(tx.commit()?);\n", ""),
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
    ("joining loses something over a place that nobody sees", "join.rs", '(value["parent"], value["profile"]) = (theirs["parent"].clone(), theirs["profile"].clone());', "let _ = theirs;"),
    ("what goes with a profile needs another question", "engine.rs", "json!(self.deleted_profiles()?).to_string()", 'String::from("[]")'),
    ("what is brought back isn't sent", "engine.rs", "put(&tx, &self.session, &version, true, true)?;", "put(&tx, &self.session, &version, false, true)?;"),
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
MARKS = "browser/src/bookmarks.rs"
NATIVE = "browser/src/protected/native.rs"
REFUSED = "bridge.refused(engine, profile, KIND, &refused)?;"
BROWSERS = [
    ("a bookmark that the browser kept counts as stored", MARKS, REFUSED + "\n        self.positions = positions;", "self.positions = positions;"),
    ("lost bookmarks aren't given again", MARKS, "bridge.present(engine, profile, KIND, &here)?;", "let _: std::collections::HashSet<String> = here;"),
    ("deleting an address that was just restored is ignored", BRIDGE, "if entity.version == 0 && t != Type::Visits && !entity.deleted && known", "if entity.version == 0 && t != Type::Visits && known"),
    ("deleting a bookmark that was just restored is ignored", BRIDGE, "if entity.version == 0 && !entity.deleted && known.as_ref()", "if entity.version == 0 && known.as_ref()"),
    ("a bookmark disappears until the space it was moved to is here", BRIDGE, "                    waits.push(place);\n", ""),
    ("a cookie that the site renewed at once is set back", NATIVE, "Jar::new(p.engine, p.shared).applied(&change)?;", "let _ = change;"),
    ("a card edited or deleted right after it arrived is another one", NATIVE, "receipts.put(p.engine, &local, &Receipt { name, seen, given })?;", "let _ = (name, seen, given);"),
    ("what sync just wrote counts as an edit", NATIVE, " && digest != given", ""),
    ("a write that failed counts as an edit", NATIVE, "&& digest != seen && digest", "&& digest"),
    ("every new card reads the whole account again", NATIVE, "receipt.is_some() || joined || same", "receipt.is_some() || same"),
    ("a card that sync never knew is deleted everywhere", NATIVE, "        if known\n            && !rows", "        let _ = known;\n        if !rows"),
    ("a card deleted elsewhere can't be saved again", NATIVE, "            } else if done {\n                receipts.forget(p.engine, &local)?;\n", "            } else if done {\n"),
    ("an IBAN deleted right after it arrived comes back", NATIVE, "added[local].as_str()", "None"),
    ("an address in a profile deleted elsewhere is dropped", "client/src/engine.rs", "            lose(&tx, &self.session, &new, now)?;\n            return", "            return"),
    ("what changed right after it arrived is put back", BRIDGE, "last == Some(ANNOUNCED) && (given.is_none()", "last == Some(ANNOUNCED) && (true || given.is_none()"),
    ("a value that arrived late counts as an edit", BRIDGE, "last.iter().chain(given)", "last.iter().chain(None)"),
    ("a value that was given once is never an edit again", BRIDGE, "                self.given.remove(&place); // it has it, or the person chose something else\n", ""),
    ("the ID of a deleted space is used again", BRIDGE, 'while matches!(part, "profile" | "space") && engine', "while false && engine"),
]

PROCESSOR = "chromium/tests/browsers.rs"
RECORDED = [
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
     "later = items.iter().filter(|(_, item)| waits.contains(&item.id))", "later = items.iter().filter(|(_, item)| false && waits.contains(&item.id))"),
    ("moving a space edits the title of each bookmark", BRIDGE, "let copied = if entity.version == -1 && old.is_some() {", "let copied = if false {"),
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
    ("a card names an address that's gone", BRIDGE, "        if let Some(known) = known.filter(|k| k.digest.as_deref() != Some(GONE)) {\n            value[field]", "        if let Some(known) = known {\n            value[field]"),
    ("the default engine isn't set when its engine comes", BRIDGE, "if t == Type::Preferences && types::write(t, &name, &value).is_some() {", "if false {"),
    ("the default engine is looked for again and again", BRIDGE, "if give && types::write(t, &name, &value).is_some() {", "if give {"),
    ("the default engine has no record until its engine has one", BRIDGE, "if to == Type::SearchEngines {\n            return", "if false {\n            return"),
    ("the default engine keeps the name it has here", BRIDGE, "if to != Type::SearchEngines || waits.as_deref() != Some(named)", "if true"),
    ("a built-in default engine needs a record", BRIDGE, ".or_else(|| Some(named.to_string()).filter(|n| is_built_in(n)))", ""),
    ("a built-in engine gets another name", "client/src/join.rs", ' && !(o.0.kind == "search" && is_built_in(&o.0.name))', ""),
    ("a device that joins brings back a built-in engine", "client/src/engine.rs", ' || key.kind == "search" && is_built_in(&key.name)', ""),
    ("a device that joins keeps a built-in engine that was removed", BRIDGE, "if contents.is_none() {", "if contents.is_none() || t == Type::SearchEngines && is_built_in(&name) {"),
    ("an address put in later hides an earlier edit", BRIDGE, "AND part = ?3 AND time = ?4 AND", "AND part = ?3 AND time = ?4 AND 0 AND"),
    ("another billing address makes another card", "client/src/join.rs", '            "address" => kind == "card",\n', ""),
    ("an address is compared with one that goes with it", BRIDGE, "entities.sort_by_key(|e| !e.deleted);", ""),
    ("a form entry goes back and forth", BRIDGE, 'if t == Type::Forms && stored["used"].as_i64() < value["used"].as_i64() {', "if false {"),
    ("merging a form entry is a use", BRIDGE, "if t == Type::Forms && entity.version != 0 && let Some(old)", "if false && let Some(old)"),
    ("what Chromium left out is not given again", BRIDGE, "self.doubt_last_updates(engine, profile, &entities)?;", ""),
    ("a restart forgets which bookmarks came last", BRIDGE, "self.last_items.insert(profile.into(), (stored, last));", "let _: Vec<String> = last;"),
    ("every change here has the last bookmarks given again", BRIDGE, "if entities.iter().all(|e| matches!(e.version, v if v == 0 || v == number)) {", "if false {"),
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
    ("a crash hides a recorded address edit", BRIDGE, "entity.version == 0 && t != Type::Visits && !entity.deleted", "t != Type::Visits && !entity.deleted"),
    ("a crash hides a recorded bookmark edit", BRIDGE, "entity.version == 0 && !entity.deleted && known", "!entity.deleted && known"),
    ("a visit replaces one that another device had at the same time", BRIDGE, "row.name))?.and_then(|c| c.value).is_some_and(|v| v[\"device\"].as_str().is_some_and(|d| d != device))",
     "row.name))?.and_then(|c| c.value).is_some_and(|_| false)"),
    ("a visit from another device replaces one here", BRIDGE, 'is_some_and(|v| v["device"] != origin),', "is_some_and(|_| false),"),
    ("the old title of another device's visit replaces its record", BRIDGE, "if !theirs && edit", "if (!theirs || true) && edit"),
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

GROUPS = {"cookies": COOKIES, "random": ENGINE, "orders": ORDERS, "history": HISTORY, "decisions": DECISIONS, "live": LIVE, "browsers": BROWSERS}

crate = pathlib.Path(__file__).resolve().parent.parent
scratch = tempfile.TemporaryDirectory(prefix="sync-rules-")
copy = pathlib.Path(scratch.name)
PARTS = ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "src", "tests", "examples"]


def update(source, target):
    """With a new time when it differs, or Cargo keeps the last rule's broken crate for the next rule."""
    if not os.path.exists(target) or not filecmp.cmp(source, target, shallow=False):
        shutil.copyfile(source, target)


def duplicate(source, target):
    target.mkdir(parents=True, exist_ok=True)
    for part in (source / name for name in PARTS):
        if part.is_dir():
            shutil.copytree(part, target / part.name, copy_function=update, dirs_exist_ok=True)
        elif part.exists():
            update(part, target / part.name)


def verdict(test, file, code, broken):
    if test in ("browsers", "recorded"):
        original, place, where = crate.parent / file, copy / "sync" / file, copy / "sync/browser"
        command = ["cargo", "test", "--release"]
        if test == "recorded":
            where = copy / "sync/chromium"
            command += ["--test", "browsers"]
    else:
        original, place, where = crate / "src" / file, copy / "sync/client/src" / file, copy / "sync/client"
        command = ["cargo", "test", "--release", "--test", test]
    source = original.read_text()
    if source.count(code) != 1:
        return False, "its code changed, so update this list"
    for name in ["client", "chromium", "browser"]:
        duplicate(crate.parent / name, copy / "sync" / name)
    shutil.copy(crate.parent.parent / "TANGENT_VERSION", copy)
    place.write_text(source.replace(code, broken))
    if test == "decisions":
        command += ["--test", "choices"]
    if test == "history":
        command += ["--lib", "--", "--skip", "vectors"]  # their file isn't in the copy
    # Each rule of the recorder has a direct test, next to the histories.
    env = {**os.environ, "RUNS": "300" if test == "recorded" else "3000", "CARGO_TARGET_DIR": str(copy / "target")}
    if test == "live":
        command += ["--", "--ignored"]
        env |= {"RUNS": "3", "SERVER": str(crate.parent / "server")}
    try:
        result = subprocess.run(command, cwd=where, env=env, capture_output=True, text=True, timeout=600)
    except subprocess.TimeoutExpired:
        return False, "timed out without a test result"
    output = (result.stdout + result.stderr).splitlines()
    if any("could not compile" in line for line in output):
        return False, "doesn't compile"
    if result.returncode == 0:
        return False, "NOBODY NOTICED"
    if not any("test result: FAILED" in line for line in output):
        return False, "no failing test: " + " ".join(output[-3:])[:200]
    reasons = [line for line in output if line[:1].isdigit() and ": " in line and " | " not in line] or [line for line in output if "panicked" in line]
    return True, reasons[0][:90] if reasons else "it failed"


def unbroken(test):
    """Nothing may fail by itself, or every rule would count as noticed."""
    file, code = GROUPS[test][0][1:3]
    return verdict(test, file, code, code)[1] == "NOBODY NOTICED"


bad = 0
GROUPS["recorded"] = RECORDED
some = [a for a in sys.argv[1:] if a not in GROUPS]
groups = [a for a in sys.argv[1:] if a in GROUPS] or GROUPS
if "browsers" in groups:
    groups = [*groups, "recorded"]
for test, rules in GROUPS.items():
    rules = [r for r in rules if not some or any(text in r[0] for text in some)]
    if test not in groups or not rules:
        continue
    if not unbroken(test):
        sys.exit(f"{test} fails without breaking anything")
    for name, file, code, broken in rules:
        good, why = verdict(test, file, code, broken)
        bad += not good
        print(f"{'ok ' if good else 'BAD'} {name}: {why}", flush=True)
scratch.cleanup()
sys.exit(f"{bad} broken rules weren't noticed" if bad else 0)
