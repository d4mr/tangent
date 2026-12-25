# Tangent Sync Protocol

Version 1.

Tangent Sync keeps a person's browser the same on all their devices. They sign in with an email address and a
password. Everything is encrypted on the device, and the server stores and orders changes it cannot read.

This document is enough to write a client or a server from scratch. It doesn't depend on Tangent, Chromium or any
hosting company. What Tangent itself syncs, and how to run and check its code, is in the [sync overview](../sync/README.md).

**Must**, **must not** and **may** mean what they usually mean in a standard.

1. [Overview](#1-overview)
2. [Conventions](#2-conventions)
3. [Keys and encryption](#3-keys-and-encryption)
4. [Records](#4-records)
5. [Syncing](#5-syncing)
6. [The account](#6-the-account)
7. [Calls](#7-calls)
8. [What records contain](#8-what-records-contain)
9. [Running a server](#9-running-a-server)
10. [Security](#10-security)
11. [Checking an implementation](#11-checking-an-implementation)

## 1. Overview

- An **account** has an email address, a random **master key** that only its devices know, and one **store**.
- The store is a numbered list of **uploads**. Each upload contains **records**. A record is one bookmark, one
  password, one cookie.
- A device downloads what it hasn't seen, merges it with one rule (the later edit wins), and uploads its own changes.
- The server refuses an upload from a device that hasn't seen everything yet. So there is always one order, and no
  device overwrites something it doesn't know about.
- A socket tells open devices about new uploads at once. It is only a faster download.

The server knows the email address, network addresses, device names, the app's name and version, and the number, size and timing of records. It never
learns the password, the recovery key, the master key or anything inside a record.

## 2. Conventions

- Everything on the wire and inside records is JSON (RFC 8259) in UTF-8. Numbers are whole and below 2^53.
- `bytes` are written as base64url without padding (RFC 4648). Their length is exact, and anything else is refused.
- Times are milliseconds since 1970 in UTC.
- `‖` joins bytes. `u16` and `u32` are big-endian. Text in quotes stands for its ASCII bytes.
- Ignore JSON fields you don't know. Inside records, also keep them (section 5.3).
- `HKDF(key, salt, label)` is HKDF-SHA256 (RFC 5869) with `label` as its info and 32 bytes of output.
- `SEAL(key, context, text)` is AES-256-GCM (NIST SP 800-38D) with a fresh random 12-byte nonce and `context` as additional data.
  The result is nonce ‖ ciphertext ‖ 16-byte tag.

All randomness must come from the operating system's secure generator.

## 3. Keys and encryption

### 3.1 Master key

32 random bytes, made by the first device. Master keys of an account are numbered from 1. From each come:

| Key | How | Used for |
|---|---|---|
| ID key | `HKDF(master, "", "tangent-sync/1/ids")` | Record IDs |
| Record key | `HKDF(master, record ID, "tangent-sync/1/record")` | One record |
| Key proof | `HKDF(master, "", "tangent-sync/1/key-proof")` | Shows the server that a device has the master key |
| Old-key key | `HKDF(master, "", "tangent-sync/1/old-keys")` | Earlier master keys (section 5.6) |

### 3.2 Password

1. Normalise the password to Unicode NFC and encode it as UTF-8. Don't trim or change it otherwise.
2. `stretched = Argon2id(password, salt)` (RFC 9106, version 0x13) with a random 16-byte salt, 65,536 KiB of memory, 3 passes, 4
   lanes and 32 bytes of output.
3. `login = HKDF(stretched, "", "tangent-sync/1/password/login")`. This goes to the server.
4. `lock key = HKDF(stretched, "", "tangent-sync/1/password/lock")`. This never leaves the device.

These settings are fixed in this version. A client must refuse others, and salts that aren't 16 bytes, so that a server can't weaken the password.

A new password must have at least 15 characters and must not be on a list of leaked passwords. Clients must not send the password
itself, or a hash of it, to anyone to check that.

### 3.3 Recovery key

20 random bytes, made on the device and shown to the person once. `login` and `lock key` come directly from those bytes, with the labels
`tangent-sync/1/recovery/login` and `tangent-sync/1/recovery/lock`.

It is written in Crockford base32 as 32 characters, followed by 4 check characters, in groups of four. The check characters are the
first 20 bits of SHA-256 of the 20 bytes. When reading one, ignore case, spaces and hyphens, read `O` as `0`, and `I` and `L` as `1`.

```
9F4K-2M7Q-X0TB-…
```

### 3.4 Locks

A lock is the master key, sealed with a lock key. The server stores one for the password and one for the recovery key.

```
password lock = SEAL(lock key, "tangent-sync/1/lock/password" ‖ account ID ‖ u32 key number
                               ‖ salt ‖ u32 memory in KiB ‖ u32 passes ‖ u32 lanes, master key)
recovery lock = SEAL(lock key, "tangent-sync/1/lock/recovery" ‖ account ID ‖ u32 key number, master key)
```

Adding another way in later, such as a passkey, means adding a lock. Nothing else changes.

## 4. Records

### 4.1 Contents

Before encryption a record is a JSON object:

```json
{"kind": "space", "profile": "", "name": "3f2a9c1e-…", "time": 1765843200000, "value": {"title": "Work", "…": "…"}}
```

| Field | Meaning |
|---|---|
| `kind` | What it is (section 8) |
| `profile` | The profile it belongs to, or `""` for the list of profiles itself |
| `name` | Identifies the item within its kind and profile |
| `time` | When it was last edited (section 5.2) |
| `value` | The item |
| `deleted` | `true` instead of a `value`. For an item in a folder, `parent` says where it was |
| `format` | Only if older apps would misread the record (section 8.5). 1 if missing. A deletion never has one |

### 4.2 Record ID

```
ID = first 16 bytes of HMAC-SHA256(ID key, u32 length of kind ‖ kind ‖ u32 length of profile ‖ profile
                                           ‖ u32 length of name ‖ name)
```

The same item has the same ID on every device. To the server it's noise.

### 4.3 Sealing

```
sealed = SEAL(record key, "tangent-sync/1/record" ‖ account ID ‖ record ID ‖ u16 days, padded contents)
```

`days` is how long the server keeps the record, or 0 for ever. Contents are padded with spaces at the end, which JSON
ignores, up to the next of 128, 256, 512, 1,024 and so on bytes, and above 4,096 to the next multiple of 4,096.

On the wire a record is:

```json
{"id": "bytes16", "days": 0, "sealed": "bytes"}
```

After opening a record, a client must compute the ID from the contents and treat the record as unreadable if it differs.

A record is at most 256 KiB sealed. An edit that doesn't fit is a lost edit (5.4), and the account keeps what it has. Everything else goes on.

## 5. Syncing

### 5.1 What a device remembers

- Its copy of every item, including deletions, with edit times.
- **Waiting:** which items it has changed or must send again.
- **Store ID** and **position**: the number of the last upload it has fully processed.
- **Read everything:** a mark that it must do a full read (section 5.4).
- **Newer:** items whose latest record has a higher format than it knows.
- **Readable:** the highest format it knew at the last full read, the number of its way of reading (section 5.4), and whether every record since then could be read.
- What the person turned off (section 8).

All of it must survive quitting at any moment. Save an item and its waiting mark together, and save a position only together with, or after, the
items it covers. Note a record that can't be read in the same step as the position. Remove the "read everything" mark only once the full read is finished.

### 5.2 Edit time

When a person changes an item, its time is the current time, corrected by the difference to the server's clock (`now` in every
successful answer), and at least 1 more than the time of the version it replaces.

**Only write a deletion when something was deleted,** by the person, by a site, or by the app following its own rules. Data that's just missing was
lost, for example because an app update can't read an old file. Take it from the account again. The same goes for an entry that's there but can't be read,
also for the device's own copy of a record: don't send it, don't take it for a deletion, and do a full read.

A browser deletes something only because a record says so, never because there's no record.

An edit can be made before the browser shows what arrived for the same item. The new version has both, so it still has to be shown.

### 5.3 Merging

For every record that arrives, in order:

1. **A higher `format` than the device knows:** mark the item as newer and leave it alone. Don't send it, and keep local edits to it
   waiting. Ask the person to update the app.
2. **Unreadable:** ignore it, note that there was one (5.1), and mark the device's own copy as waiting if it has one.
3. **A `kind` the device doesn't know:** ignore it. Never delete it. An app that knows it later does a full read then (5.4). `days` belongs to the kind and never changes.
4. **Otherwise the later `time` wins.** If the times are equal, the server's wins. If the arriving one wins, take it and remove the waiting mark.
   If the device's own wins, mark it as waiting. For a profile or space, a deletion wins over every edit, whatever the times say.

When editing a record, keep every field inside it that you don't know.

Deletions are records like any other. They are never removed, except where the item itself would have ended by then (`days`).

**A deleted profile or space stays deleted,** even if another device changes it at the same time. Its ID is never used again, and later edits to it are lost edits (5.4).

**A deleted profile takes along what's in it.** A device that has or receives a record with that `profile` writes a deletion for it. Its time is the record's own plus 1, so that all devices write the same. If
that was an edit the device hadn't sent yet, it's a lost edit (5.4). So is everything new or changed that a browser still finds in its own stores for that profile.
It removes the profile from the computer only after looking at all of them.

**There is always a profile.** A device that deletes the last one, or learns that it was deleted, makes a new one first and moves the spaces there. Deletions of profiles are sent after everything else, and only once the device
has another profile. So no device ever sees an account without one, even if two devices each delete one of two profiles.

### 5.4 The loop

1. **Full read** if the store ID changed, the mark is set, or a month has passed since the last one. Set the mark when a new kind of data was
   turned on, also by an update that knows more kinds, or when the device signed in again. Another version of the app, newer or older, sets it if
   it knows another highest `format` than the last full read did, if a record since the start of that read couldn't be read, or if it can't tell.
   An app also has a number for its way of reading. It raises that when it takes something from records that it dropped or got wrong before without
   noticing, and another number than at the last full read sets the mark too. Otherwise an update needs no full read, because the device has every
   record that the new version can use.
   Download everything from 0 with an empty "newer" list and merge the last record of each ID. Then mark as waiting every item the device has that the store doesn't. A missing
   item was lost, not deleted, so it must not be deleted locally.
2. **Download** everything after the device's position and merge it.
3. **Upload** waiting items, as many as fit, naming the position. If the server answers that the device is behind, go to 2.
4. Remove the waiting mark from each item that hasn't changed since it was sent. The answer's number is the new position.

If an answer is lost, change nothing and go to 2. The device will find its own upload there.

While the socket is open, a device can skip step 2 if it has downloaded since the socket opened and every message after that had the next number. The server still turns the upload away if something is
missing. Don't skip it while the device has data that never synced (5.5), and download now and then anyway. After an upload whose number is the position plus 1, there's nothing to download either.

A device may let changes wait to send them together, but never deletions, sign-ins or sign-outs. It sends everything that waits, in the order of the edit times, before it quits. An upload that arrives from
another device is no reason to send what waits.

An item past its `days`, counted from its edit time, is removed locally and not sent.

**Before deleting a lot,** ask the person, and upload nothing until they say yes. Count all waiting deletions of a kind, in all profiles:

| Kind | Ask if more are deleted than are left, and at least |
|---|---|
| `profile`, `space` | 2, because they never come back |
| `item`, `password`, `passkey`, `card`, `address` | 5, or 2 if none are left |

- The question names every kind of which something would be deleted, with its number, not only the one that led to it. Kinds with `days` don't matter here.
- No brings all of it back, for a profile also what went with it: forget those deletions and do a full read.
- The answer is about exactly the deletions that were named. What is deleted after that, even while the question is open, counts again.
- What went with a deleted profile doesn't count, and neither does what can't be sent because its latest record is newer.

**Lost edits:** when a device's own edit loses before it was ever uploaded, doesn't fit in a record, or is made in something that another device has deleted, keep it on that device for
30 days, so the person can get it back. The latest of each item is enough. Records with `days` can't be brought back.

### 5.5 Joining with existing data

A device that already has browsing data when it signs in must finish a full read first. Then it finds out what is already in the account.

**The same thing with another ID.** Profiles, spaces, bookmarks and other things with random IDs were named separately on each device. What already has the ID of a live record in the account keeps it. If the account has a deletion under that ID, first look for a live match and, if none is found, keep the ID unless it belongs to a profile or space. Match the rest in this order, each at most once, and use the account's ID for a match:

| What | Is the same if |
|---|---|
| Profile | It has the same `title`. Also if both sides have only one |
| Space | It has the same `title` and is in the matching profile |
| Item | It has the same `type`, `title`, `url` and `split`, and its place is the same or matches. That's where the account's item is shown (8.1), which isn't always what its `parent` says. A Split View also needs the same pages in the same order |
| Card, IBAN, search engine | It has the same `number`, the same `iban`, or the same `keyword` and `url`. First find those whose whole value is the same, as defined below |
| Address | All its fields are the same |

Several can match, such as two profiles with the same title. For profiles, spaces and items, first take those that also have the same `order`. A device that has lost what it knew about the account still has that.

**What isn't in the account yet gets a new ID.** Another device may be joining at the same moment, and neither sees what the other is about to upload. With random IDs, the account would have everything twice. So the ID comes from
what the thing is matched by, and both choose the same one. It's the ID (4.2) that a record would have with `kind` `joined`, the `profile` of the thing's own record, and as `name` these texts joined by line breaks: its kind, the texts
below, and a number. The number is 1, or the next one if the account has a record or a deletion with that ID, or another of the device's own things has it. The profile and the place are already the
account's, so this goes in the order of the table above.

| What | Texts |
|---|---|
| Profile | `title`, or an empty text if the device has only one profile |
| Space | `profile`, `title` |
| Item | `profile`, or an empty text if it's in a space or folder; its place, written like `parent` (8.1); `type`, `title`, `url`, `split`, then the `url` of each page in a Split View |
| Card | `number` |
| IBAN | `iban` |
| Search engine | `keyword`, `url`. A built-in one keeps its ID (section 8) |

What has such an ID already keeps it, so joining again changes nothing. An address keeps the ID that it has on the device, because one of two equal addresses goes later anyway (section 8).

**Then, for each of the device's own records:**

| The account has | Do this |
|---|---|
| A deleted password and a live copy with the exact name derived below and the same value as the device’s password | Keep the original deleted and give the device the copy. Upload nothing |
| Nothing, or any other deletion | Keep the device's record and upload it as a new edit from when it joined |
| The same value | Nothing |
| A different value | Take the account's. Save the device's as a separate record if it's a password or a card. Everything else is kept as a lost edit (5.4) |

Here and for addresses, these fields don't count, except inside settings and what extensions saved. Two devices never agree on them, and nobody would miss them:

- `order`, `added`, `favicon`, and fields starting with `x-`
- the `address` of a card. If the account's has none, it can get the device's
- what a password's name says already: `realm`, `url`, `user`, `user_field` and `password_field`
- whether a field is missing, `null`, `false` or an empty text

**The copy of a password or card has the same name each time.** Otherwise there would be another one whenever a device is interrupted and joins again, or the next device has that password too. The name comes
from the ID (4.2) that a record would have with `kind` `copy`, the same `profile`, and as `name` these texts joined by line breaks: of a password its own name, `password` and `note`, and of a card `number`, `holder`,
`month`, `year` and `nickname`. A password gets another user name with the first two bytes of that, such as `ada (copy 3f2a)`. A card's name is all 16 bytes, written like any other ID. If the account already
has a record or a deletion with that name, it stays, and a device's different value is kept as a lost edit.

Save the lost edits in the same step that takes the account's version, so that no crash can come in between.

Never-synced data must not be given the current time, because an old password would then replace the current one.

If the account's version has a newer format, wait with that item. Once a version arrives that the device can read, do a full read and decide then.

If the device last synced with a different account, ask before mixing the two.

### 5.6 Replacing the store

A device can write a whole new store next to the old one and then switch. The switch happens only if nothing was added to the old one meanwhile, or
else the device catches up and adds the difference. The new store has a new ID, and other devices do a full read.

Two things use this:

- **A new master key.** Everything is encrypted again under the next key number. Old keys still needed to read backups are stored as
  `SEAL(old-key key, "tangent-sync/1/old-key" ‖ account ID ‖ u32 key number, old master key)`. Each time, all of them are sealed again under the newest key.
- **An old backup** that came back under an earlier master key. The server accepts no uploads to it. The first device that sees it reads it with
  the old key and replaces it with one under the current key.

The new store has every record of the old one that opens, also of kinds and formats the device doesn't know, and nothing else. What the device still wants to change or delete isn't part of
it. The full read after the switch finds that, and then it's sent like any other change, after a question if there is a lot to delete.

The server has no other reason to accept a new store, so it refuses one under the same key, and an empty one in place of one that isn't.

If nothing in an old backup opens, the new store gets what the device already got from the account or sent to it. A device that has nothing like that leaves it to another one.

### 5.7 Old versions

A download returns everything the server has, including versions that were replaced later. The server keeps enough to rebuild the state of any moment in the last
30 days (section 9.2), but not from before `since`, when the current store replaced another one. To go back, process uploads up to that moment, and save the chosen
items as new edits. Records with `days` can't be brought back like this.

A deleted profile or space comes back as a new one: with a new ID, also in what is brought back with it. What was in a deleted profile that doesn't come back goes to the first profile.

## 6. The account

### 6.1 Proofs

| Proof | How it's shown |
|---|---|
| **Password** | `login` from section 3.2 |
| **Recovery key** | `login` from section 3.3 |
| **Device** | The credential of a signed-in device. The app must ask for Touch ID, Face ID or the device PIN before using it here |
| **Email** | A code sent to the account's address |
| **Known device** | The credential of a device that is signed out now |
| **Previous password** | `login` of the password in use before this week's changes |

A device is **established** 7 days after it first signed in. Signing out a device that isn't established makes the server forget it. An established device that is signed out
becomes a known device.

### 6.2 What needs which proof

| To do this | Proofs |
|---|---|
| Create an account | Email |
| Sign in on a new device | Password, and email or recovery key |
| Sign in on a known device | Password |
| Change the password | Password and device |
| Set a new password without the current one | Any two of recovery key, device and email. Or recovery key and known device |
| Undo someone else's password change | Previous password and recovery key. Or previous password, email, and a device or known device |
| Replace the recovery key or email address | Password, established device, and email or recovery key. Without the last, it happens after 7 days |
| Replace the master key | Password, established device, and email or recovery key |
| Sign out other devices | Password and device. Or email |
| Erase the account | Password and device. Or email |

Every call that stores a lock also needs the key proof (section 3.1), so a stolen credential without the master key can't replace one. Replacing the master key needs the proofs of both keys.

Every proof in a call must be right, even if the others would do. Only for a known device that signs in, the password alone counts. Proofs are checked before waiting periods.

### 6.3 Waiting periods

1. **New devices.** A device that isn't established can't replace the recovery key, email address or master key.
2. **After a reset.** For 7 days after a password was set without the current one, nobody can do those three things. Undoing a change ends this wait.
3. **Previous password.** It stays usable for 7 days after the first change. Further changes in that week don't replace it. Replacing the master key ends it.
4. **Requests.** Replacing the recovery key or email address with only a password and an established device takes 7 days. Any signed-in device
   can cancel it, and so does signing out the device that asked. There is one request at a time, and a new one replaces it. One that falls into the 7 days after a reset waits until they're over. A
   requested address is reserved meanwhile.
5. **Erasing** takes 7 days. Signing in, setting a password without the current one, or "Keep my account" on a signed-in device cancels it. Asking by email also signs out every device. This is
   how someone who lost everything starts over: the address is free again afterwards.

### 6.4 Signing out and losing access

- Setting a password without the current one signs out every other device. So does replacing the master key, and the server then forgets them, so they need a code to sign in again.
- A device that is told it's signed out keeps its data and unsent changes. It clears the saved session, including its master key, and asks for the password.
  Signing in again opens the current master key and the earlier keys needed to read unsent changes (section 5.6).
  It must never erase data or make a new account because of an answer from the server.
- When someone signs out on their own device, ask whether to keep or remove the data there, and say if changes haven't been sent yet.
- Removing it signs the device out first. If the server can't be reached, remove nothing. Then everything goes, also what sync never sends, the master key and the
  device's ID and token, so signing in again needs a code. It's never sent as a deletion. If it's interrupted, the device finishes before it does anything else.
- Signed-in devices don't expire.

### 6.5 Announcements

The server sends an email for every new device, password change, reset, sign-out of other devices, changed or requested recovery key or email address, new master key
and request to erase. Changing the address also writes to the old one. Signed-in devices show open requests and their end, from `GET /v1/account`.

## 7. Calls

All calls are HTTPS under the server's address. Bodies and answers are JSON. Every call names the app and its version, as three numbers, and signed-in calls also carry the device's token:

```
Sync-App: Tangent/1.2.0
Authorization: Bearer <account ID>.<device ID>.<token>
```

A device makes its own 16-byte ID and 32-byte token and keeps them when signed out. The server stores only SHA-256 of the token.

Failures have a suitable HTTP status and this body:

```json
{"error": "slow_down", "message": "Too many tries. Wait a little.", "seconds": 40}
```

| Status | `error` | What to do |
|---|---|---|
| 400 | `bad_request` | Fix the client |
| 401 | `signed_out` | Ask for the password. Keep everything |
| 403 | `wrong_proof` | Something the person typed is wrong |
| 403 | `code_needed` | The password is right and the device is new. A code was sent. Ask for it and repeat the call |
| 403 | `must_wait` | A waiting period applies until `until` |
| 403 | `update_needed` | This version of the app can't sync any more (section 9.4). Stop syncing, close the socket and ask for an update |
| 409 | `behind` | Download, then try again |
| 409 | `store_changed` | Do a full read |
| 409 | `taken` | The address can't be used. Only someone with its code gets this answer |
| 413 | `too_large`, `full` | Send less, or the account reached its limit |
| 422 | `undeliverable` | The address doesn't accept the server's emails at the moment, so no code was sent. Ask to check it or to try again tomorrow |
| 429 | `slow_down` | Wait `seconds`, which is also in the `Retry-After` header |
| 5xx | `unavailable` | Try again later, waiting longer each time, with some randomness |

An answer with another status than 200 and without this body isn't from the server. A proxy, a Wi-Fi sign-in page or the server's host sent it. Treat it like
`unavailable`, whatever its status is, so that none of them can sign a device out.

In the tables below, `proofs` is an object with any of `password`, `recovery`, `previous` (each a 32-byte `login`) and `code` (six digits).
`device` is `{"id": bytes16, "token": bytes32, "name": "Ada's MacBook"}`. A name has 1 to 100 characters.
`password` as a new value is `{"salt": bytes16, "memory": 65536, "passes": 3, "lanes": 4, "login": bytes32, "lock": bytes}`, and `recovery` is `{"login": bytes32, "lock": bytes}`. `old_keys` is a list of `{"key": 1, "sealed": bytes}`.

Email addresses that differ only in upper and lower case are the same. Every successful answer also has `now`.

### 7.1 Before signing in

| Call | Body | Answer |
|---|---|---|
| `POST /v1/codes` | `email`, `for`: `sign-up`, `recover`, `account` or `new-address` | Always the same, whether or not the address has an account |
| `POST /v1/accounts` | `email`, `code`, `account` (a random 16-byte ID), `password`, `recovery`, `key_proof`, `device` | `store`, `now` |
| `POST /v1/salts` | `email` | `current` and `previous`, each `{salt, memory, passes, lanes}`. Made-up but steady values if there are none |
| `POST /v1/sign-in` | `email`, `proofs`, `device` | `account`, `key`, `lock` (the password lock), `old_keys`, `store`, `now` |
| `POST /v1/recover` | `email`, `proofs`, `device` | `ticket`, `account`, `key`, and as `lock` the recovery lock, the previous password's lock or `null`, depending on the proof |
| `POST /v1/recover/finish` | `ticket`, `password`, `key_proof` | Like `sign-in`. The device is now signed in and all others are signed out |

`recover` covers every way to set a password without the current one, including undoing a change. A signed-in device names itself in `device` as well.

- A code works once, for 10 minutes and five tries, and only for what it was requested for. A wrong, used or old code is `wrong_proof`.
- The code for signing in is sent by the call itself, when it answers `code_needed`.
- A device the account knows sends its credential with `POST /v1/codes` too. Its codes, their number and their tries are separate, so a stranger can neither use up nor replace them.
- Changing the address ends all codes sent before.
- Someone who asks for a code without having an account, or with an address that has one when signing up, gets an email that says so.
- A ticket works once, for 10 minutes. Any sign-out or changed proof ends it.
- `POST /v1/accounts` can be repeated with the same account ID, password and device after a lost answer.

### 7.2 The account

| Call | Body | Answer |
|---|---|---|
| `GET /v1/account` | | `email`, `key`, `devices`, `established_at`, `reset_wait_until`, `request`, `erase_at`, `now` |
| `POST /v1/account/password` | `proofs`, `password`, `key_proof`, `sign_out_others` (`true` or `false`) | |
| `POST /v1/account/recovery-key` | `proofs`, `recovery`, `key_proof` | `until` if it has to wait |
| `POST /v1/account/email` | `proofs`, `email`, `new_code` (sent to the new address) | `until` if it has to wait |
| `POST /v1/account/keep` | | Cancels the request and the erasing, both |
| `POST /v1/account/erase` | `proofs`. Without a device also `email` | `until` |
| `POST /v1/devices/sign-out` | `devices`: a list of IDs, `"others"` or `"all"`, and `proofs`. Without a device also `email` | |

A device needs no proof to sign out only itself. Without a device, `"others"` is the same as `"all"`. Erasing with a code instead of the password counts as asking by email.

In `GET /v1/account`, `devices` are the signed-in ones, each with `id`, `name` and `established_at` (section 6.1). The other `established_at` is the asking device's. `request` has `what` (`recovery-key` or `email`), `device`, `until` and,
for an address, the new `email`. What doesn't apply is `null`.

### 7.3 Records

**`GET /v1/records?store=…&after=41`**

```json
{"store": "bytes16", "key": 1, "since": 1764000000000, "last": 57, "now": 1765843200000, "more": false,
 "uploads": [{"n": 42, "at": 1765843100000, "records": [{"id": "…", "days": 0, "sealed": "…"}]}]}
```

`since` is when this store became the current one. Uploads come in order, at most about 1 MiB per answer. With `more`, ask again after the last `n`. Without it, the device's position is `last`.
Numbers can be missing from the list. Without `store`, the answer is for the current one. With an old one it is `store_changed`.

**`POST /v1/records`** with `{"store": "…", "key": 1, "after": 57, "records": […]}`

In one transaction the server checks that the device is signed in, that `store` and `key` are current and that `after` is the last number, stores the upload, and only then
answers `{"n": 58, "now": …}`. It stores all of it or nothing. A wrong `key`, or an `after` beyond the last number, is `store_changed`. A body is at most 1 MiB. An upload has at least one record,
and the same ID must not appear twice in it.

**`GET /v1/socket`** opens a WebSocket with the two subprotocols `tangent-sync-1` and the credential from above. The server picks the first.

- The server sends `{"store": "…", "upload": {"n": 58, "at": …, "records": […]}}` for every upload by another device. Process it if `n` is the
  position plus 1. Otherwise download.
- After sign-in or sign-out the server may send the text `devices` to remaining devices. Clients that cache the device list should refresh it
  from `GET /v1/account` on this hint and whenever the socket opens. The server may omit the hint. In that case the list can stay stale until the next explicit
  device-list refresh or reconnect. Ordinary record downloads do not refresh membership. Older clients respond to the hint by downloading changes.
- It closes with code 4001 when the device was signed out, and 4002 when the store changed.
- The device sends the text `ping` every 60 seconds and gets `pong`. If it sends anything else, the server closes the socket with 1008.
- A device has one socket. Opening another closes the first with 1000.
- After connecting, download once. Without a socket, download when the app opens and every few minutes.

### 7.4 Replacing the store

| Call | Body | Answer |
|---|---|---|
| `POST /v1/stores` | `key`: the account's number if the current store is under an earlier one, or else the next | `store`: the ID of a new, empty store that only this device can write. It's removed after a day |
| `POST /v1/records` | As above, with the new store's ID | |
| `POST /v1/stores/switch` | `from`, `after`, `to`, `last`. For a new master key also `proofs`, `password`, `recovery`, `key_proof`, `old_key_proof`, `old_keys` | |

`last` is the number of the new store's last upload, so that an unfinished store is never switched to. Before switching, the device must read the new
store back and compare it. If the old store changed meanwhile, the answer is `behind`. If `from` isn't the current store, or `to` is gone, it's `store_changed`. A device has one new store at a time.
An empty store is `bad_request`, unless the current one has nothing in it either.

## 8. What records contain

Every profile and every space syncs, also those without an open window. Incognito windows never do.

Passwords, cards and IBANs sync by default. Only cookies are a separate choice. On each device, the person can turn off cookies across all profiles or exclude single sites.
The device then neither takes nor sends those cookies. It forgets what was waiting, and the account keeps what it has. When cookies are turned on again, do a full read and join as in section 5.5. Spaces need profiles, and items need both.

- **IDs** inside records are 16 random bytes written as lowercase UUID text, such as `3f2a9c1e-7b40-4d5e-9a31-c0de15f00d42`, and are the same on all devices. A device ID is written as in section 7.
- **Names with several parts** join them with a line break (U+000A) in the order shown. A part that's missing is empty, and its line break stays.
- **The whole app:** records that don't belong to one profile have `profile` `""`.
- Every field of a value may be missing. Fields starting with `x-` are free for other apps.

| `kind` | `name` | `days` | `value` |
|---|---|---|---|
| `profile`, whole app | Profile ID | 0 | `title`, `icon`, `color`, `order` |
| `space`, whole app | Space ID | 0 | `profile` (the ID of the profile it belongs to), `title`, `icon`, `theme`, `order` |
| `item`, whole app | Random ID | 0 | A bookmark, saved tab, folder or Split View (section 8.1) |
| `password` | Realm, page address, user name, user name field, password field | 0 | `realm`, `url`, `user`, `user_field`, `password_field`, `password`, `note`, `added`. `never`: `true` if the person doesn't want to save one for this site |
| `passkey` | Credential ID | 0 | `site`, `user`, `user_id`, `key` |
| `address` | Random ID | 0 | Contact fields as in the HTML `autocomplete` attribute |
| `card` | Random ID | 0 | `number`, `holder`, `month`, `year`, `nickname`, `address` (name of an `address` record). Never the security code |
| `iban` | Random ID | 0 | `iban`, `nickname` |
| `form` | Field name, the text typed into it | 400 | `used` (last time), `count` |
| `setting` | Setting name | 0 | Section 8.4 |
| `site-setting` | Setting name, host | 0 | Section 8.4 |
| `search` | Random ID. A browser's built-in engines have fixed ones, see below | 0 | `keyword`, `title`, `url`, `suggest_url` |
| `permission` | Permission, site, embedding site | 0 | `state`: `allow`, `ask` or `block`. Section 8.4 |
| `word` | The word | 0 | `true`. The personal dictionary |
| `extension` | Extension ID | 0 | `store` (`chrome` for the Chrome Web Store), `version` (the newest one that the person has agreed to on any device. A device installs the store's current version, and asks for its permissions if that isn't this one), `enabled`, `incognito`, `sites` (`all` or `click`) |
| `extension-sites` | Extension ID | 0 | List of match patterns: where it may always run, although `sites` is `click` |
| `extension-data` | Extension ID, key | 0 | `data`: what the extension saved under this key with `storage.sync`, any JSON value |
| `device`, whole app | Device ID | 0 | `title`, `platform`, `version` |
| `tabs` | Device ID, space ID | 90 | `tabs`: a list of tabs, each with `url`, `title` and `label` (a name the person gave it). An older app also wrote `favicon` and `active`, which nothing reads. A Split View is one entry with `split`, `share` (section 8.1) and its own `tabs`. Only that device writes it, and like a cookie (section 8.2) not again within 5 minutes |
| `archived` | Tab ID | 90 | A tab the browser closed because nobody used it: `url`, `title` or `label` (a name the person gave it), `at` (when the page was visited), `space`, and for a page of a Split View `split`, `share`, `with` and `place` (section 8.3) |
| `visit` | Random ID | 90 | `url`, `title`, `at`, `via`, `device` (section 8.3) |
| `visits-deleted` | Random ID | 90 | `url`, or `from` and `to`, or all three (section 8.3) |
| `sign-in` | Site | 400 | `id` of the last sign-in by the person |
| `sign-in-joined` | Site | 400 | `id` of a sign-in that a device already had when it joined |
| `sign-in-ended` | Site, sign-in ID | 400 | `true` |
| `cookie` | Site, sign-in ID, cookie name, domain, path, partition | 400 | Section 8.2 |

`icon` is what the person chose: an emoji, or `phosphor:` and the name of an icon from the Phosphor set. `favicon` is the website's own, as PNG in `bytes`, at most 32 by 32 pixels
and 4,096 bytes. `color` is `#rrggbb`. `theme` is `colors` (up to three), `grain` and `translucency` (0 to 100) and `appearance` (`light` or `dark`).

The edit time of a `form` is its `used`, so its 400 days count from there too.

If two addresses of a profile are the same (5.5), an app may delete one of them, and then always the one with the lower name. If each device chose for itself, two could delete one each, and the address would be gone. The higher one never goes because of the lower one, even if the account has already deleted the lower one when the browser reports its choice.
The cards that name it get the name of the other one.

A card may be uploaded before its address, and then without it. Once the address has a record, the device adds its name. If a card names an address that a device doesn't have, show the card without one and leave the record as it is.

**Built-in search engines** sync too, so that the person can rename or remove one everywhere. Those that come with Chromium have the ID that it uses itself, the same on every device: `485bf7d3-0215-45af-87dc-538868` or
`ec205736-edd7-4022-a9a3-b431fc`, and six digits. A device that joins never changes such an ID. If the account has a deletion of one, the device removes it as well, because it only came with the browser.

**Deleting** something writes a `deleted` record for it. Deleting a space does the same for every item in it, and deleting a profile for its favorites, its bookmarks and all records with that `profile`. In both cases only items already shown on that device go with it. The space or profile comes last.
A profile's spaces aren't deleted with it: move them to another profile first. One that another device moves into it meanwhile belongs to the first profile, and an item that another device adds to a deleted space is in `bookmarks` (8.1).

**Moving a space to another profile** changes `profile` in its record and nothing else. Its items are in the space, wherever that is.

### 8.1 Order and folders

| Field of an `item` | Meaning |
|---|---|
| `type` | `link` or `folder` |
| `title`, `url`, `icon`, `favicon`, `added` | `added` is when it was made |
| `profile` | Whose `favorites`, `bar` or `bookmarks` it is in. Doesn't count for an item in a space or folder |
| `parent` | `space:<ID>`, `favorites`, `bar` (the bookmarks bar), `bookmarks` (all others) or `item:<name>` |
| `order` | Digits `0` to `9` and `a` to `f`, and the last one isn't `0`. Items are sorted by it as text, then by name |
| `split` | Makes a folder with two to four links a saved Split View: `side-by-side` or `stacked`. With more, fewer or anything else in it, it's an ordinary folder |
| `share` | With two pages, the first one's part of the Split View, from 1 to 9,999 ten-thousandths. 5,000 if missing. Three or four pages are equally large |

Profiles and spaces have an `order` too. To place something between two others, choose an `order` that sorts between theirs, such as `48` between `4` and `5`.

Moving something changes only its own record, so two devices can make a tree that doesn't fit together. Every device shows it the same way, without writing anything:

1. A space or item whose profile doesn't exist belongs to the first profile.
2. If an item's parent is deleted, go to the `parent` in that deletion, and so on.
3. If the parent doesn't exist or isn't a folder, show the item in `bookmarks`.
4. If folders are inside each other in a circle, the one with the highest name is shown in `bookmarks`.

### 8.2 Cookies and sign-ins

Two devices can be signed in to one site separately, and mixing their cookies breaks the site. So each sign-in has a random ID, and cookies name
the sign-in they belong to. "Site" is the registrable domain. Everything here is within one profile.

A cookie's value has `name`, `value`, `domain`, `path`, `partition` (the top-level site of a partitioned cookie), `expires` (missing for a session cookie), `host_only`, `secure`, `http_only` and
`same_site` (`none`, `lax`, `strict` or `unspecified` when the site omitted it). Keep the source scheme, source port and priority
as `x-chromium.source_scheme`, `x-chromium.source_port` and `x-chromium.priority`. A partition with a cross-site ancestor has
`cross-site ` before the top-level site in its name and value so the two partitions can never replace one another. A partition
with a nonce stays on its device. A cookie that was removed is written with an empty `value` and `expires` 0, the way websites remove them.

A site's **current sign-in** is the one in `sign-in`, unless it ended. Otherwise the one in `sign-in-joined` counts only if it has not ended
and is newer than the site's last `sign-in` and every `sign-in-ended` for that site. Give each new sign-in, join or sign-out a time later than
all three kinds of record already known for that site. A sign-out only ends the ID it names.

1. **Joining:** when cookie sync is turned on, a device with cookies for a site that has no current sign-in uploads them with a new ID and writes `sign-in-joined`. If there is one already, the device
   keeps its own cookies and doesn't share them, until the next sign-in at that site. The same goes for a site that is new on the device later, and for one that's shared again. Each site joins only
   once: cookies that were there before the app started again are nothing new.
2. **Receiving `sign-in-joined`:** take the cookies only if the device has none for that site.
3. **Signing in:** the device makes a new ID and uploads the cookies, and after them, or in the same upload, a `sign-in` record. Other devices replace all their cookies for that site with
   these, unless the person signed in, signed out or cleared cookies there later on that device, or it joined later with cookies of its own.
4. **Cookies changed by the site** are uploaded under the same ID. They never make a device switch. Compare all of the site's cookies with the records, so that cookies which came from sync are no change.
   A cookie is removed only if the site, the person or the browser deleted it. If it's just missing, set it again from its record.
   Some sites change the same cookies every few seconds. So if one changes less than 5 minutes after it was sent, let it wait, and send all that wait together once every 5 minutes, each with its
   latest value. Removing a cookie doesn't wait, unless the account has it as removed already. Cookies of a site that wait go along when another cookie or sign-in of that site is sent.
5. **Signing out** writes `sign-in-ended`. Every device using that ID, or an earlier shared sign-in that it replaced, removes the site's cookies. It never changes the other two records.
6. **Clearing cookies** in the browser isn't signing out. The device stops following that sign-in, and nothing is sent.
7. **Not shared:** cookies of incognito windows, of sites the person excluded, and of device-bound sessions.
8. Replacing a site's cookies must survive quitting halfway. Remember which sign-in the device is switching to before touching the first cookie, and start again if it didn't finish.

Record each change with its cause. A replacement is one insertion. Expiry and eviction remove individual cookies.
A site removes a cookie by overwriting it with one that has expired. When it removes the last cookie this way, the sign-in ends.
The same removal by the person clears the site locally, even if a visitor cookie arrives immediately. Hold individual manual
removals until the end of the operation so a clear never uploads its first part. A partial or interrupted read proves no removal.

A sign-in needs both use of the site's sign-in page or a password and a new HttpOnly cookie, in either order less than a minute apart.
If the person signs in during an unfinished replacement, keep that sign-in local. Stop the replacement and send nothing,
because the cookies still there may belong to either sign-in.
Use that same minute after this device takes cookies from another device. If the site then expires an HttpOnly cookie or its last
cookie by overwriting it, treat that as refusal here. Stop sharing that site on this device on the first refusal, before sending
a removal or `sign-in-ended`. Name the profile and site in status. Sharing it again starts with rule 1.

### 8.3 History

In a `visit`, `device` is the ID of the device it happened on, and `via` is how the page was opened: `link`, `typed`, `form`, `reload` or `other`.

A `visits-deleted` record removes visits on every device, including ones that are uploaded later: with `url`, all visits to it up to the record's edit time, with `from` and `to`, all visits from the one to the other, and with all three, only those to that page in that time.
With only one of `from` and `to` it removes nothing.
The device that writes it also writes a `deleted` record for each of those visits it has.

An `archived` record says that a tab was closed and can be opened again from the history. There's one per page, because one page of a Split View can go by itself.

- **It's written once.** Its `time` is when the tab was archived. Opening the tab again, on any device, or deleting the page from the history deletes the record.
- **A deletion's time is one millisecond after that of the record it deletes**, not the current time. So it wins in any order, also against the same record from a device that was away or joins later. The same tab archived again later has a later time and wins. A device accepts it as archived again only if that's more than a minute later, because clocks differ.
- `visits-deleted` removes it like a visit, by its `url` and `at`, also if it's uploaded later. The device that notices deletes the record.
- Without `space`, the space was deleted. If the space is one the device doesn't have yet, the tab waits for it.
- The pages of a Split View have the same `time` and the same `with`, the tab ID of its first page. `place` counts from 0. `split` and `share` are those of section 8.1. A page whose other pages were deleted is an ordinary tab.
- The `url` has to be one that `tabs` could have. Pop-ups that a page opened stay on the device, because the address of a sign-in is meant for it alone.
- A device that lost its list, for example because its file was damaged, has removed nothing. It takes the list from the account again.

### 8.4 Settings and permissions

A setting is one record, so that two devices changing different settings don't collide. For the same reason a setting that differs per website is one `site-setting` per host.

| Setting | Value |
|---|---|
| `startup` | `restore` or `new` |
| `default-search` | Name of a `search` record. As long as a device doesn't have that engine, it keeps its own default. A device's own choice of an engine without a record waits for that record, and until then an older choice stays in the account. If the engine was deleted, the choice in the account replaces the device's own, whichever is older. Without one in the account, the device's choice waits for the engine to come back |
| `pinned-extensions` | List of extension IDs in the order of the toolbar. One that isn't installed yet stays in it |
| `search-suggestions`, `ask-where-to-save`, `https-only`, `do-not-track`, `block-third-party-cookies`, `offer-passwords`, `fill-addresses`, `fill-payments`, `check-spelling`, `offer-translation` | `true` or `false` |
| `languages`, `spelling-languages` | List of language tags (BCP 47), the preferred one first |
| `zoom`, also per site | Percent |
| `engine`, only per site | `chromium` or `webkit` |
| `translate`, only per site | `always` or `never` |
| `sidebar-auto-hide`, `sidebar-address`, whole app | `true` or `false` |

Other names start with the app's own prefix, such as `x-tangent-devtools`. A device that doesn't know a setting, or can't use its value, leaves the record alone and keeps
its own setting. After an app update it looks at those records again.

In a `permission`, the first part is the name from the Permissions standard, such as `notifications` or `camera`. The site is an origin, `[*.]` and a domain for all its subdomains, or `*` for the default. A permission given
only once, or for a USB device and the like, isn't synced.

### 8.5 Adding kinds and fields

Names starting with `x-` are free for other apps. Please propose others in the repository. Never change the meaning of an existing field. Add a new one.

**Different app versions on one account** are normal, so a new version has to leave the older ones working:

- A new field, setting or kind needs nothing else. Older apps keep it without using it.
- If older apps would misread a record, it gets a higher `format`, inside the encrypted contents. They leave it alone and ask for an update (section 5.3), and everything else keeps syncing. Release an app that reads the new format first, and write it only
  in a later release, so that few people ever see that message.
- Sync what something means, never a file or a data type of the browser. Those change with every version.

**Chromium browsers** keep what has no place here in `x-chromium`: `rest` is the remaining fields of Chromium's own message for it, in ordinary base64 (RFC 4648, section 4) without padding, and `of` a checksum of the fields that `rest` depends on. If it no longer fits, ignore `rest`.
Settings without a name in section 8.4 are called `x-chromium.` and Chromium's name for the preference. Only accept preferences that Chromium itself would sync. Other apps can ignore all of this, and must keep it when they edit a record.

## 9. Running a server

A server needs HTTPS, WebSockets, a way to send email, and a database with transactions.

### 9.1 Must

1. Do each call in one transaction, including the check that the device is signed in. Answer only once it is safely stored.
2. Count `days` from when a record was stored.
3. Keep the account apart from the store, so that restoring a store never brings back an old password or a removed device.
4. Encrypt `login` values and locks again, with a secret that isn't in the database. Keep a copy of that secret offline, or no backup can be used. Refuse to run with a different one, because every account would seem not to exist.
5. Give the store a new ID whenever its contents come from a backup. Keep the old-key entries for as long as backups exist.
   Backups must not keep what was removed for longer than 60 days, and erasing an account erases its backups.
6. Never tell whether an address has an account, in answers or noticeably in timing.
7. Slow down attempts by address and by network. Count known devices separately, so nobody can lock an owner out.
8. Keep addresses, credentials, codes and bodies out of logs.

### 9.2 Merging old uploads

The list of uploads must not grow for ever. A server may merge uploads stored more than 30 days ago: for each ID only the newest record among them stays, under its
own number. Records with `days` have no old versions, so their replaced ones may go at any time. Records past their `days` are removed.

### 9.3 Restoring everything

If the whole database is lost, account records are restored too, as they were last, never as they were at an earlier moment. Then every device is signed out, no device counts as known, and people sign in with their password and an emailed code. Devices upload what's missing.

Answer no calls until every account is back. Otherwise someone could sign up with an address whose account isn't there yet.

### 9.4 Stopping a faulty version

If a version of an app turns out to damage data, the server can stop it. It then answers every call of sections 7.3 and 7.4 from that version with `update_needed`. Everything about the account still works, so people can sign in, sign
devices out and erase the account.

A stopped app keeps working by itself and keeps its waiting edits. After the update it goes on as usual and sends them. Until then it asks again now and then, such as every 30 minutes and when it starts, in case it was stopped by mistake.
Its message and where the update comes from are the app's own, never something the server sent.

This is for emergencies. Versions that are only old keep syncing (section 8.5).

## 10. Security

**What the server can do.** Refuse service, hold changes back, and give a brand-new device an old copy. It can't read, change or invent
a record, or present one item as another. Devices that were there before notice older versions.

**If the whole server is stolen,** data is as safe as the password. Each guess costs a full Argon2id run. The recovery key can't be guessed.

**If one thing is stolen,** nothing is lost: a password, an inbox, a recovery key or a signed-out device alone can't read anything. A signed-in device can be used to read what's
already on it, and can't remove the owner.

**If two are stolen,** the thief can often read the data. For a week he can't replace the recovery key, email address or master key, unless he has the password, an
established device, and the email or recovery key. An owner who holds two proofs besides gets the account back in most cases. [account_rules.py](sync-protocol/account_rules.py) prints every case.

**A signed-out device** keeps what it already had. After a theft of an unlocked device, replace the master key and change important passwords.

**Quantum computers** would break today's public-key encryption. Nothing here uses any: keys come from Argon2id, HKDF and random numbers, and AES-256 stays strong. Only the HTTPS connection exchanges keys that way. Someone who records it
today and can break it later learns the email address, the token and the `login` value, which still leaves them guessing the password, one Argon2id run at a time. Servers and apps should therefore offer the hybrid key exchange X25519MLKEM768 in TLS 1.3.

**Not covered:** malware on a device, a weak password after a server theft, and someone who holds a password, an established device and the inbox. To any service, that person is the owner.

In 2026 researchers published [25 attacks](https://www.usenix.org/conference/usenixsecurity26/presentation/scarlata) on three password managers, assuming a
hostile server. Their causes, and what rules them out here:

| Cause | Here |
|---|---|
| Keys held by the company, sharing, unchecked public keys | None of these exist |
| Encryption without tamper protection, old formats kept alive | One authenticated format, and no fallback |
| Fields that can be swapped between items | The whole item is sealed under its own ID |
| The server lowers the password settings | They're fixed in the client |
| Replaying or dropping old entries | Devices notice older versions, except brand-new ones |

A signed-in device can't empty an account at one blow either. Deletions are uploads like any other, so what they deleted can be brought back for 30 days (section 5.7). Replacing the store would end that, so it takes
the proofs for a new master key (section 6.2), or a backup that is older than the current key.

Clients must not ask for the password on a website, because a hacked website could steal it.

## 11. Checking an implementation

Everything above serves these promises. Check them on the real code, with random histories of several devices, and not only with examples: most mistakes are in combinations that nobody thought of.

- **The same everywhere.** Once everything is sent and fetched, all devices have the same.
- **Nothing is deleted by accident.** Only what a person, a site or a rule above deleted, never what's missing or unreadable.
- **An answer covers what was named.** Nothing is sent that needed a question and didn't get a yes, and a no brings everything back.
- **What's turned off stays here.** No way leads out: not an edit, not what was waiting, not a new master key, not a backup.
- **Nothing is lost silently.** An edit that loses before it was uploaded can be brought back, and so can what joining replaced.
- **No app damages what it can't read,** whether that's an unknown kind, a newer format or a broken record.

All of it holds when the app quits at any moment, answers get lost, clocks are wrong, the server loses data or gets an old backup, the master key changes, and apps of different versions share the account.

1. **Known values.** [vectors.json](sync-protocol/vectors.json) has inputs and expected results for every formula in sections 3 and 4.
2. **Rules.** These run in plain Python, try random or all orders of events, and break each rule on purpose to show that it matters:
   - [sync_rules.py](sync-protocol/sync_rules.py): section 5 and folders
   - [account_rules.py](sync-protocol/account_rules.py): section 6
3. **A reference client and server** are in [`sync/`](../sync/). `sync/check.sh` runs all their tests.
4. **Your server.** The server's tests run against any address. Its [README](../sync/server/README.md) says how.
5. **Your client.** Wrap it in a small program that takes the commands of [device.rs](../sync/client/examples/device.rs), and put it on one account with the reference client:

   ```sh
   cd sync/client && cargo build --release --example device
   OLD=/path/to/your/program cargo test --release --test versions -- --ignored
   ```
