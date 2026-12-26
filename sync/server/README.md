# Tangent Sync server

The reference server for the [Tangent Sync Protocol](../../docs/sync-protocol.md), as a Cloudflare Worker. It stores and orders
encrypted changes and looks after accounts. It can't read what it stores.

## Account emails

[Frame.tsx](email/Frame.tsx) owns the React Email layout, mark, text styles,
button and code block. After changing it or [the renderer](email/build.mjs),
run `npm run email` and commit [the output](src/email.generated.ts) too.
`npm test` regenerates the templates in memory and rejects stale output.
The server uses only these strings and [the text-slot formatter](src/mail-view.ts)
at runtime. The Worker has no React runtime.

[Mail](src/mail.ts) owns the wording. Account rules still select the recipient,
code and event. The provider adapter expands queued notices at delivery so
the encrypted outbox stays small. Account emails have no links or tracking.
The static mark has the same URL for everyone.

## Tests

Needs Node 24 or newer, and `python3` for one of the files.

```sh
npm install
npm test            # everything
npm run typecheck
```

Nothing here talks to Cloudflare. The tests run the server in Miniflare on this computer.

| File | What it checks |
|---|---|
| `test/protocol.test.ts` | Every call and every error of section 7, over HTTP |
| `test/proofs.test.ts` | The table in 6.2 for every call, device and set of proofs, then waiting periods, erasing and emails |
| `test/model.test.ts` | The account rules against [account_rules.py](../../docs/sync-protocol/account_rules.py), in every state the model can reach |
| `test/merge.test.ts` | Random histories with merging, against a model that never forgets. `MERGE_ROUNDS=15000 MERGE_SEED=1` runs more |
| `test/objects.test.ts` | Crashes, races for an address, hibernation, alarms, limits, and what is stored and logged |
| `test/backup.test.ts` | Backups: random histories that stop, fail, lose data and go back to any moment, and what they cost. `BACKUP_ROUNDS=6000 BACKUP_SEED=1` runs more |
| `test/restore.test.ts` | Backups and restoring as Cloudflare runs them, with R2 and a Workflow |
| `test/admin.test.ts` | The dashboard: what accounts write about themselves, also when that fails, and that nobody gets in without Cloudflare Access |

### Trying out a client

```sh
npm run local       # PORT=8787 unless you set another
```

This starts the server with test hooks. It keeps everything in memory and sends no emails. To read them:

```sh
curl http://127.0.0.1:8787/test/mail -d '{"to": "ada@example.com"}'
```

`/test/clock` with `{"ahead": 604800000}` moves the server's clock a week ahead. `test/worker.ts` lists the other hooks. They are only
in that file, so a deployed server doesn't have them, whatever its configuration.

### Testing another server

```sh
SYNC_SERVER=https://sync.example.com SYNC_HOOKS=https://hooks.example.com node --test test/protocol.test.ts
```

`SYNC_HOOKS` (by default the server's address with `/test`) must answer `POST /mail` with `{"to": "…"}` by a list of `{to, subject, text}`,
oldest first. The six-digit code has to be on a line of its own. Some tests also need `POST /clock` and are skipped without it. `SYNC_HOOKS_KEY` is sent
to the hooks as a bearer token, and `SYNC_EMAILS`, such as `test+*@example.com`, says which addresses to use: the `*` becomes something random.
`proofs.test.ts` needs `/mail`, `/clock`, `/alarm`, `/inspect` and `/inspect-address`. Run the two files one after the other
(`--test-concurrency=1`), because they share the clock. The server must allow many calls a minute from one network.

## What is where

The rules don't know Cloudflare. They use a database through the three functions in `db.ts`.

| File | What's in it |
|---|---|
| `src/account.ts` | The account: proofs, waiting periods, devices. Every method is one call in one transaction |
| `src/store.ts` | Uploads, merging old ones, replacing the store |
| `src/address.ts` | An email address: which account claims it, its codes, and how often it was tried |
| `src/codes.ts`, `src/secrets.ts`, `src/mail.ts`, `src/wire.ts`, `src/db.ts` | Codes and counting, everything that uses the secret, the emails, checking what arrives, the database interface |
| `src/worker.ts`, `src/http.ts` | The calls over HTTP |
| `src/versions.ts` | Which app calls, and stopping a version |
| `src/report.ts` | What the log says about an error: its kind and Cloudflare's code, never its message |
| `src/backup.ts` | Backups of one account: what has to be written, what can go, putting it back |
| `src/restore.ts` | The Workflow that an operator starts to restore accounts |
| `src/summary.ts`, `src/summaries.ts` | The row that each account writes about itself for the [dashboard](#dashboard), and writing, finding and removing those |
| `src/admin` | The dashboard, a Worker of its own: who gets in (`access.ts`) and its calls (`dashboard.ts`) |
| `admin` | The dashboard's page, in React and StyleX. `build.ts` puts it into one HTML file inside the Worker, so it loads nothing from elsewhere |
| `src/account-object.ts`, `src/address-object.ts`, `src/object.ts` | The two kinds of Durable Object: transactions, sockets, alarm, sending emails |
| `cloudflare.config.ts` | Which servers there are, their bindings and settings |

There is one object per account, and one small object per email address, named by an HMAC of the address.

**The account owns its address.** The address object only says which account to ask. To sign up, an account first claims the address and
then stores it. If the server stops in between, the same call can be repeated. Anyone else who shows a code for that address makes the
account let go of a claim it doesn't use.

**One row per upload.** Rows older than 30 days are merged into rows of up to 1 MiB, about once a week and only for accounts with such rows. Replaced
records with `days`, such as cookies, have no old versions to keep. They go each time that the store has grown by 8 MiB, so a new device downloads few of them.

**Emails about the account** are stored in the same transaction as the change, and sent after it. If that fails, the alarm tries again every 5
minutes for a day. Codes are sent at once or the call fails.

### Limits

| | |
|---|---|
| Store | 500 MB (`STORE_LIMIT_MB`), and as much again for each new one being written |
| Body, record | 1 MiB, 256 KiB |
| Signed-in devices | 50 |
| New stores being written | 1 per device, 4 per account |
| Codes | 5 an hour per address, 5 an hour for each device that the account knows, and 5 an hour for signing in to an account |
| Wrong tries of a code | 5 by devices that the account knows, and 5 by anyone else |
| Attempts by strangers | 20 an hour per address |
| Wrong proofs | 10 an hour for each device that the account knows |
| Calls without a device | 60 a minute per network (`NETWORK_LIMIT`). Cloudflare counts this separately in each of its locations |

Answers that depend on whether an address has an account take at least `EVEN_ANSWER_MS`.

## Deploying

`npm install` puts Cloudflare's `cf` here. Every `cf` command in this folder needs `--mode` with the name of a server.

1. Sign in: `npx cf auth login`. To use a separate account for this folder, see `npx cf auth create` and `npx cf auth activate`.
2. Set up a domain for sending: `npx cf email-sending subdomains create --zone example.com --name example.com`, then look
   at `npx cf email-sending subdomains list --zone example.com` and `npx cf email-sending subdomains dns status <subdomain-id>`.
3. Make a private bucket for the backups: `npx cf r2 buckets create --name <bucket> --mode staging`. Don't give it a public address or rules that delete files.
   Then add your server to `SERVERS` in `cloudflare.config.ts`, such as `production`: its own address, the one it sends emails from, and the bucket.
   Make the database for the [dashboard](#dashboard) now too, or remove `ADMIN_DB` from the server's `env` if you don't want one.
4. Make the secret, outside of this repository, and put the `SECRET_CHECK` that this prints there too:

   ```sh
   npm run secret -- ~/sync-server-secret.json
   ```

   Keep two copies offline, in different places. Without it nobody can sign in and no backup can be used. Cloudflare never shows it again, and it can't be
   changed later. To see whether a copy is the right one, run the same command on it. With any other secret the server refuses every call and stores nothing.
5. Look at what would happen: `npx cf deploy --mode production --dry-run`
6. Deploy: `npx cf deploy --mode production --secrets-file ~/sync-server-secret.json`. Later deployments don't need the file.

Then sign up once from a client and look at the logs. The server logs only errors, without addresses, credentials or contents.
Before people rely on it, restore a test account once, as described under [Backups](#backups).

### Emails

Cloudflare limits how many emails an account may send a day, and a new account's limit is low. `npx cf email-sending limits get` shows it. Have it raised
before people sign up: once it's reached, nobody gets a code, so nobody can sign up or sign in on a new device. Devices that are signed in aren't affected.

Cloudflare sends nothing more to an address for a while after its mailbox was full, and for good after it didn't exist or someone reported an email as spam.
Asking for a code then fails with `undeliverable`. If someone asks for help with that:

```sh
npx cf email-sending suppressions list
npx cf email-sending suppressions delete <suppression-id>
```

### Staging

`staging` in `cloudflare.config.ts` is a server like the real one, with its own accounts, secret and address. What will be released is tried out there first.
Its emails are real, so `test/mailbox` is a second Worker that receives them: `npx cf deploy --mode mailbox --secrets-file <file with a KEY>`.

All tests together send more emails and make more calls than one person may. For them, deploy `--mode staging-testing`. It's the same server, but its emails
go straight to that mailbox, one network can make ten times as many calls, and backups are written after a minute instead of a day. Deploy `--mode staging`
again afterwards, and sign up once with a real email.

Then every call of the protocol, and two devices with the browser's own code for the network, can be tried against it:

```sh
export SYNC_SERVER=https://sync-staging.example.com SYNC_HOOKS=https://inbox-staging.example.com
export SYNC_HOOKS_KEY=… SYNC_EMAILS='test+*@inbox-staging.example.com'
node --test test/protocol.test.ts
(cd ../browser && cargo test --release -- --ignored)
```

What Cloudflare does there that the local server doesn't:

- Turning on Email Routing, even for a subdomain only, also adds records at the top of the domain: an SPF record (`v=spf1 include:_spf.mx.cloudflare.net ~all`)
  and a DKIM key. If the domain's email is handled by someone else, that SPF record says their emails are fake. Save `npx cf dns records list` before and compare
  it after. Delete that SPF record; the key does no harm.
- For some seconds after a deployment, a call can end in Cloudflare's own `500` or `error code: 1104`. Apps try again.
- A deployment may close sockets, at once or later. Apps connect again at different times, and a socket that doesn't answer a ping counts as closed.
- Log lines arrive up to a minute late. A code that couldn't be sent says why there, for example `E_DAILY_LIMIT_EXCEEDED`.

### Stopping a faulty version

If a version of an app damages data, stop it. Nothing it sends arrives any more, it asks for an update, and people can still manage their account.

1. Put it into your server's `stopped` in `cloudflare.config.ts`. `before` is the first version that's fine, and `from` can be left out:

   ```ts
   stopped: [{ app: "Tangent", from: "1.3.0", before: "1.3.2" }],
   ```
2. `npm run typecheck && npx cf deploy --mode production`. The type check finds a version that isn't one.

Its next call is refused. A device that changes nothing meanwhile notices within 30 minutes. What people changed while it was stopped is sent after the update, so if the version also
damaged data on the device, the update has to repair that before it syncs.

## Dashboard

A page for whoever runs the server: every account with its email address, when it was last used, its devices, uploads and storage. Opening one asks the account
itself, and also shows its uploads in each of the last 24 hours. It can't change an account, and has nothing that people sync.

It's a Worker of its own, so the server that apps talk to has no such calls. Each account keeps one row about itself in a D1 database
([the table](migrations/0001_accounts_summary.sql)):

- It's written at once when something about the account changes, such as its devices or address. While devices only sync, it's written every 15 minutes at most, and
  after the alarm that backs their uploads up. So "last used" can be 15 minutes behind, and the rest a day. Opening an account brings its row up to date.
- Nothing waits for it. If the database can't be reached, that's logged, syncing goes on, and the next write makes up for it.
- Only erasing an account waits: the account isn't gone before its row is.
- "Last used" is the last time that a signed-in device read, uploaded or connected. An account that was added later (step 6) starts with its last upload or new device. If it
  was made before accounts noted when, "signed up" is the earliest time that's left.

### Setting it up

The page is behind Cloudflare Access. The Worker also checks the token that Access puts on each request, and answers nothing without a valid one, or if it doesn't
know which are valid. For `production`; for `staging`, the mode is `admin-staging` and the names are in `cloudflare.config.ts`.

1. Make the database and its table. The second command needs the ID that the first one prints:

   ```sh
   npx cf d1 create --name tangent-sync-admin-production --mode production
   npx cf d1 migrations apply <database-id> --mode production
   ```

2. In Cloudflare's dashboard under Zero Trust, make a self-hosted application in Access for the dashboard's whole address, with one policy that allows only
   your own email address. Do this before the Worker is there.
3. Put both of these into a file outside of this repository, such as `~/sync-admin-access.json`. The first is your team's domain, the second the application's "Audience tag":

   ```json
   { "ACCESS_TEAM_DOMAIN": "<team>.cloudflareaccess.com", "ACCESS_AUD": "<64 digits and letters>" }
   ```

4. Deploy the server, so that accounts write their rows: `npx cf deploy --mode production`
5. Deploy the dashboard: `npx cf deploy --mode admin --secrets-file ~/sync-admin-access.json`. Later deployments don't need the file.
6. Accounts add themselves when they're next used. To add all of them now, copy the IDs of their objects, press + on the page and paste them there:

   ```sh
   npm run -s backfill -- production | pbcopy
   ```

   The same makes the table again if it's ever lost.

To check that it's closed, `curl -i https://<dashboard address>/api/accounts` must answer with a redirect to the sign-in page of Access, and never with accounts.

## Backups

Each account writes its own backups to a private R2 bucket, a day after its first change that isn't in there yet. An account without changes does nothing and costs only
its storage. Nothing in the bucket can be read without the server's secret and the person's master key.

| File | What's in it |
|---|---|
| `<account>/account/<time>` | The account as it is now, sealed with the server's secret, without devices, codes and waiting requests. Written at once when it changes, and only the newest is kept |
| `<account>/store/<store made>/<copy started>/<key number>/<from>-<to>-<last>` | The uploads after `from` up to `to`, in the rows that the server has, so there can be a few others too. A copy of a store is one file with everything, or several of up to 8 MiB, then one for each later backup |

- Any moment of the last 30 days can be restored. A copy is complete once a file ends at `last`.
- A new copy is started when the store was replaced, when uploads are missing, and when the server has removed something and the copy is 30 days old. The old one goes 30 days
  after that. So what someone deletes is gone from the backups at most 60 days after it's gone from the server.
- Erasing an account erases its backups too. If the bucket can't be reached, the alarm tries again until it can.
- Addresses aren't in there by themselves. They come back with the accounts that own them.

### Restoring accounts

Don't use Cloudflare's own point-in-time recovery for this. An account and its store are in one database, so it would also bring back old passwords and removed devices.

1. Find the account's ID. If you only have its email address, download what the server knows about that address, and look:

   ```sh
   name=$(npm run -s secret -- ~/sync-server-secret.json ada@example.com)
   npx cf durable-objects export --mode staging --worker tangent-sync-server-staging --class AddressObject --name="$name" -o address.sqlite
   sqlite3 address.sqlite 'SELECT facts FROM address'
   ```

2. Start it. `accounts` is a list of IDs, or `"all"`. Name a moment **before** the damage. Without one it's the newest there is, with the damage in it.

   ```sh
   npx cf workflows instances create tangent-sync-server-staging-restore --mode staging --params '{"accounts": ["<id>"], "moment": "2026-12-17T10:00:00Z"}'
   ```

3. See how it's going:

   ```sh
   npx cf workflows instances get <instance id> --workflow-name tangent-sync-server-staging-restore --mode staging
   ```

   `output` says how many were `restored`, why others `failed`, and which are `unfinished` after three hours. Those go on by themselves.

It can stop anywhere and goes on from there, one file at a time, so a big account is no problem. Until the last file is in, devices keep using the old store.
Then they read the new one and send what it doesn't have. What was there before is saved first, so if the moment was wrong, restore again to another one.

An account that still exists keeps its password, devices and address, and only gets its store back. One that's lost comes back with all of it except its devices:
people sign in with their password and an emailed code. If its address belongs to another account by now, it stays as it is and `failed` says so.

If everything is lost:

1. Set `closed: true` for the server in `cloudflare.config.ts` and deploy it with the **same secret**. Until it's set back, every call gets an error that apps try
   again after, so nobody signs up with an address that's about to come back.
2. Restore `"all"`, without a moment.
3. Once nothing is unfinished, set `closed: false` and deploy again.

Three things a restore can't do:

- Bring back what was stored less than a day before everything was lost and is on no device any more. The same goes for a store that was replaced on the day it changed.
- Undo what a person or a faulty app deleted, as long as devices have newer records. Those are sent again and win. To stop such an app, see
  [Stopping a faulty version](#stopping-a-faulty-version).
- Help anyone without the server's secret. Keep its copies apart from the bucket.

### What they cost

An account that's used every day and stores 40 uploads a day takes about 32 writes to R2, 67 alarms and 2.7 times the size of its store in a month.
An account that isn't used only costs its storage.

## Running your own

On your own Cloudflare account: the steps above.

Elsewhere there's no ready-made server yet, but the rules can be used as they are. You need to write what the three object files do:

- The three functions of `db.ts`. [`test/sqlite.ts`](test/sqlite.ts) does it for SQLite in Node. The tables have no column for the account,
  so use one database file or schema per account and per address.
- One call at a time per account, each in a transaction.
- After each change: close sockets of devices that aren't in `live()`, send `letters()`, and run `tidy()` at the time that `due()` says.
- Claiming addresses as in `create`, `changeEmail` and `letGo` in `account-object.ts`.
- Another `Mailer`, and something that limits calls per network.
- For backups: the four functions of `Bucket` in `backup.ts`, which any storage for files can do. Call `step()` when it's due, until there's nothing left to do.

Then run `test/protocol.test.ts` against it.
