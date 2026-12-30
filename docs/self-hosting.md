<!-- SPDX-License-Identifier: AGPL-3.0-only -->
# Self-hosting the YapStack sync relay

YapStack sync is **end-to-end encrypted**. The relay is a **blind store**: it holds
only ciphertext and opaque metadata, runs no CRDT engine, decrypts nothing, and its
only outbound calls are to the object storage and database **you** configure (one
metadata-only HEAD per upload check and one DELETE per garbage-collected blob; no
telemetry, no check-ins, no kill switch).
There is **no admin key** and **no feature gating** in a self-host deployment —
self-host is always the maximum tier (entitlements resolve to `AllowAll`). This is
licensed **AGPL-3.0-only**; a fork of the server (or any crate) must share back under
AGPL.

The stack is four containers (one is a one-shot bucket initializer) wired by one `.env`:

| Service | Role |
|---|---|
| `server` (`yapstack-server`) | the blind relay: auth, changeset store/fan-out, audio + snapshot presigning |
| `postgres:16` | metadata + **ciphertext** blobs, tenant isolation via RLS |
| `minio` | S3-compatible object storage for **encrypted** audio (and, once compaction ships, encrypted bootstrap snapshots) |

## Install

```sh
cd deploy
cp .env.example .env
# Edit .env and fill in the five blank secrets, each from its own:
#   openssl rand -hex 32
docker compose up -d --build
```

Compose won't start while one of those is blank, and the relay refuses an example value or a
`JWT_SECRET` under 16 characters. The log of `migrate` or `server` names the setting.

The server serves on `http://localhost:8080` (`YAPSTACK_HTTP_PORT`). Check health:

```sh
curl -s http://localhost:8080/health      # {"status":"ok"}
curl -s http://localhost:8080/sync/info   # protocol/min-client/engine versions; NO billing_url
```

In the desktop app, open **Settings → Sync**, choose **No, set up sync** and enter your relay's
address on the server step (behind TLS in production, see below). The app probes it and
tells you if it is unreachable, not a YapStack relay, or newer than this app.

## What the relay never sees

- Note bodies, segments, sessions, folders, chat, dictation → **ciphertext only**.
- Audio WAV/MP3 and the bootstrap snapshot → **ciphertext only**, in MinIO. Bytes flow
  **client ↔ MinIO** directly via presigned URLs; they never pass through the relay,
  which only computes the signatures (pure local HMAC).
- Email + auth verifier + KDF salts + wrapped vault keys → yes, but the wrapped keys are
  inert without the user's password/recovery code. Anyone who gets a copy of the relay's
  database can try passwords against it, so each account needs a strong, unique one. **Lost password + lost recovery code
  = unrecoverable data** — there is no server-side reset (true E2E).

## The `yapstack_app` (non-owner) role — RLS note

Every tenant-scoped table is `ENABLE` + `FORCE ROW LEVEL SECURITY` with a fail-closed
predicate keyed on a transaction-local `app.tenant_id` guard (see
`crates/yapstack-server/migrations/0001_initial.sql`). `FORCE` RLS applies even to the
table owner **but not to a Postgres superuser** — a superuser (or any role with the
`BYPASSRLS` attribute) bypasses row security entirely. So tenant isolation does **not**
hold "regardless of role": **it holds only when the serving connection is a non-owner,
non-superuser role.** If the server connects as a superuser, the RLS policies are inert
and the only isolation left is the hand-written `workspace_id = $tenant` predicates in
the queries. That is why the serving connection must be `yapstack_app`.

The migrations create that **non-owner** role, `yapstack_app`, and grant it only
`SELECT/INSERT/UPDATE/DELETE` on the tenant tables (plus `EXECUTE` on the SECURITY
DEFINER `yapstack_lookup_login` used by the pre-tenant login/recover paths). The DB init
script (`deploy/postgres-init/00-yapstack-roles.sh`) creates it with `LOGIN` + the
`YAPSTACK_APP_PASSWORD` password so the **serving** connection runs as this non-owner —
it can never own tables or bypass RLS.

Migrations are the **only** step that needs `CREATE` on schema `public`, so they run as
the owner. The serving role never runs DDL: at start it only checks that every migration it
ships has been applied, unchanged, and refuses to start if not (see
[If the relay refuses to start](#if-the-relay-refuses-to-start)).

- **Default compose:** a one-shot `migrate` service applies the schema as the DB
  **owner** (`POSTGRES_USER`), then the long-running `server` connects as the non-owner
  `yapstack_app` role. This is the zero-config path **and** the hardened posture — no
  extra steps.
- **Managed Postgres caveat:** the pre-tenant login lookup runs through a SECURITY
  DEFINER function owned by the migration owner. This bypasses RLS correctly when that
  owner is a superuser (the compose default) or any `BYPASSRLS` role. On a managed
  provider where even the migration owner is a plain non-superuser table owner subject to
  `FORCE` RLS, grant that owner `BYPASSRLS` (or run migrations as a role that has it) so
  the login lookup can bridge the pre-tenant read.
- **Schema upgrades:** see [Upgrading](#upgrading) below.

### Replacing an example secret

Earlier versions of `.env.example` came with `CHANGE-ME-…` values, and a relay still using one
won't start after an upgrade. Nothing stored is lost. Set a new value in `.env`, then run
`docker compose up -d`:

| Setting | What changes |
|---|---|
| `JWT_SECRET` | every device signs in again |
| `SERVER_PEPPER`, `MINIO_ROOT_PASSWORD`, `YAPSTACK_APP_PASSWORD` | nothing your devices notice |
| `POSTGRES_PASSWORD` | Postgres only reads it when the database is first created, so also set it there **before** running `up`: `docker compose exec postgres sh -c 'psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c "\password"'` (type the new value twice) |

## Upgrading

Every relay upgrade is: **back up first**, the database and the storage, pull the new image,
run the one-shot migrate step as the database owner, restart the server, then update the apps.

```sh
cd deploy
docker compose exec -T postgres pg_dump -U "$POSTGRES_USER" -Fc "$POSTGRES_DB" > yapstack-pre-upgrade-$(date +%F).dump
# back up storage too: step 2 of the backup runbook below
docker compose pull --ignore-buildable && docker compose build server
docker compose run --rm migrate      # applies any new migrations as the owner
docker compose up -d server
```

Migrations are additive and re-run safe (sqlx records what has been applied), so a
second `migrate` run is a no-op. If the migrate step fails, stop there: the running relay
isn't affected until you restart it. What the current set adds on top of a relay that was
deployed before the device-lifecycle work:

| Migration | Adds | Operator-visible effect |
|---|---|---|
| `0010` | `devices.recovery_grant_at` | none (enables recovery on a lost-only-device account) |
| `0011` | `devices.recovered_at` | none (enables "set a new password" right after a recovery sign-in) |
| `0012` | `revoked` device state | none until someone removes a device from Settings → Sync |
| `0013` | `login_nonces` table; **revokes every device-bound refresh token** | **every device is asked to sign in once** after the upgrade; nothing else changes on the device (its encryption key and local data are untouched) |
| `0014` | `devices.sync_capability` + `capability_seen_at`; the per-tenant `tenant_sync_capability` floor row | none at first. Each device's pull now records the sync capability level it reports. Once a release raises the floor, devices below it are asked to update before they can sync. Deploy this before the app release that sends the level. The default `min_client_version` also becomes the prerelease floor `1.0.0-alpha.0`; set it explicitly if you want a higher minimum |
| `0015` | `audio_objects.pending_sha256` + `pending_at` | A recording that is uploaded again stays available until the new copy has arrived. **The relay itself must be able to reach `MINIO_ENDPOINT`** (the compose default is fine), see below |
| `0018` | `pair_permissions` table, `devices.removed_at`, and the `yapstack_sweep_pair_permissions()` function | none. Holds the enrolment permissions of device pairing, which the relay deletes within 15 minutes. Removals from now on record when they happened |
| `0019` | `refresh_tokens.reissued` | none. A device that lost the reply when it renewed its sign-in can ask again, where before it had to sign in again |
| `0020` | `users.recovery_version`, `recovery_saved`, `recovery_changed_at`, `recovery_changed_by` | none. Lets an approved device replace the account's recovery code |
| `0021` | `device_roster.wrapped_keyring` and the `vault_key_envelopes` table | none. Prepares the relay for changing an account's encryption key, which no app does yet. **Once an account has changed its key, don't go back to a relay from before `0021`.** That relay doesn't give devices the earlier keys, so they can't read older notes, and it takes notes sealed with the old key without telling the device |

From the release with `0015` on, the relay checks its own storage at `MINIO_ENDPOINT`. About a
minute after it starts it goes back to the earlier copy of any recording whose re-upload never
arrived, then deletes copies that were replaced more than 7 days ago. If it can't reach
storage it deletes nothing, logs `can't check object storage`, and new copies of re-uploaded
recordings aren't handed to other devices until it can.

Two things to know about `0013`:

- The relay's protocol version is **2** from this migration on. **App builds from
  before it can still sign in but cannot sync** (their sign-in binds no device and every
  write is refused), so update the apps right after the relay. A newer app against a
  relay that has not been upgraded refuses to sign in with "update the relay".
- The token revocation is an `UPDATE` on a table under `FORCE ROW LEVEL SECURITY`. It
  takes effect when the migration runs as a role that bypasses RLS — the compose
  default (`POSTGRES_USER` is the Postgres superuser). On a managed Postgres where the
  migration owner is a plain non-superuser, grant it `BYPASSRLS` for the upgrade (see the
  managed-Postgres caveat above); otherwise old sessions keep working until their
  30-day refresh tokens expire, and devices are not forced to re-sign-in.

Access tokens issued before the upgrade stay valid for at most 15 minutes.

### If the relay refuses to start

The relay and the migrate job look up each migration they ship in the database, by number
and contents. What you see in the log, and what to do:

| Situation | What happens | What you do |
|---|---|---|
| New, empty database | the migrate job sets it up and logs `database migrated` | nothing |
| Upgrade, migrate job not run yet | the relay stops with `the database is missing migration(s) 0015` | run the migrate job, then start the relay |
| A migration with a lower number than the newest one arrives late | the same as any upgrade | the same: run the migrate job |
| An older relay on a newer database (during an upgrade, or after going back) | it starts | nothing |
| Two relays or migrate jobs started together | one migrates, the other waits and then finds nothing to do | nothing |
| A migration fails half-way | it is undone, and the migrate job stops with `migration 0015 failed and was undone` and the reason. Migrations before it stay, which the previous relay doesn't mind | leave the previous relay running, fix the cause and run the migrate job again |
| The database was migrated by an unreleased build, and that migration has changed since | the relay and the migrate job stop with `migration 0015 in this database isn't the one this relay ships`, and change nothing | go back to the build that migrated it, or restore the backup from before it and run the migrate job. For a test relay, start with an empty database |

If the unreleased build had the same migration as the release, there is nothing to do.
A relay that connects as the database owner applies missing migrations itself when it starts.

### Object storage image

MinIO stopped publishing images and archived its source in 2026, with published security holes
left unfixed. Its old images can no longer be pulled, so the compose file now uses
[Silo](https://github.com/pgsty/silo), a maintained fork of MinIO under the same licence
(AGPL-3.0), for Intel/AMD and ARM.

Nothing needs migrating. The service is still called `minio`, and the `minio-data` volume, the
`MINIO_*` settings and the ports stay as they are. One thing changed: the web console (`9001`)
now listens on the host alone. To open it from another machine, see
[Who can reach MinIO](#reverse-proxy-tls). If you pointed the compose file at a different
storage image or at S3, keep your setting.

The volume is opened in place, so before this upgrade:

1. Back up the storage as well as the database (step 2 of the [backup runbook](#backup-runbook)).
2. Keep a copy of the old image if you might want to go back. It can't be downloaded again:
   ```sh
   docker save -o minio-old-image.tar minio/minio:latest
   ```

The image is pinned by version and digest, so `docker compose pull` never changes it by itself.
New versions arrive with relay releases.

## Reverse proxy (TLS)

Terminate TLS at a proxy in front of the relay; never expose plaintext HTTP publicly.
Presigned URLs and bearer tokens are capabilities — TLS protects them in transit.

Caddy example:

```
sync.example.com {
    reverse_proxy 127.0.0.1:8080
}
storage.example.com {
    reverse_proxy 127.0.0.1:9000
}
```

Then set `MINIO_PUBLIC_ENDPOINT=https://storage.example.com` in `.env` so presigned
audio/snapshot URLs point clients at the public MinIO hostname, and restart. Keep
request-body limits generous on the `/audio/*` and `/snapshot/*` paths — clients upload
**directly to MinIO**, but the presign POSTs are small. `/sync/push` needs 8 MB: a long
note goes up in one request.

**Who can reach MinIO.** Devices upload and download audio straight from MinIO's API, so its
port (`9000`) listens on every address of the host by default, including your home network.
Without a signed URL or the root password it hands out nothing stored. If a proxy on the same
machine fronts it, as above, set `MINIO_API_BIND=127.0.0.1` in `.env` so the proxy is the only
way in. If your devices reach the relay over a home network with no proxy, leave it alone and
set `MINIO_PUBLIC_ENDPOINT=http://<the host's LAN address>:9000`. MinIO's web console (`9001`)
is only for you, so it listens on the host alone: open it there or through an SSH tunnel
(`ssh -L 9001:127.0.0.1:9001 your-host`), or set `MINIO_CONSOLE_BIND` to another of the host's
addresses.

**Rate limiting behind the proxy.** The relay throttles `login`, `signup`, `push` and
device pairing per client IP. Behind TLS termination it only sees the proxy's address, so it trusts the
`X-Forwarded-For` header **only** when the connecting peer is a configured trusted proxy
— otherwise it fails **closed** (ignores XFF and keys on the peer, so a spoofed header
can't rotate into fresh buckets). Set `YAPSTACK_TRUSTED_PROXIES` in `.env` to the source
IP the relay sees your proxy connect from (with the compose stack, that's the Docker
bridge gateway, typically `172.x.0.1` — `docker network inspect` shows it). Leave it
unset only if the relay is exposed directly with no proxy in front.

Without `YAPSTACK_TRUSTED_PROXIES` behind a proxy, every client shares the proxy's
address. All clients then share one rate-limit bucket, and device pairing stops at 4
sessions at once across the whole relay. The proxy must **append** the address it sees
the client connect from to `X-Forwarded-For`, as Caddy does by default and nginx does
with `$proxy_add_x_forwarded_for`. It must not pass on the header the client sent in its
place: the relay takes the rightmost address that isn't a trusted proxy.

**Pairing sessions.** The relay holds at most 4,096 pairing sessions at once. The log
warns when more than 80% are open (at most every 10 minutes), and when it refuses pairings
because it is full (at most every 10 seconds). Ordinary use stays far below this; filling it takes about 1,024
accounts on more than 256 separate networks. If you see these warnings, look for many
sign-ups from a few networks.

**Optional signup gate.** To keep a private relay from accepting open sign-ups, set
`YAPSTACK_SIGNUP_INVITE` to a shared secret. When set, `POST /auth/signup` requires a
matching `X-YapStack-Invite` header (constant-time compared); unset leaves signup open
(the default). Login, refresh, and recovery are unaffected.

Notes on scale: SSE live-push (`GET /sync/stream`) is best-effort; **pull is the source
of truth**. Running more than one app server requires a `LISTEN/NOTIFY` (or Redis) bus
for cross-server SSE fan-out; a single relay needs none.

## Backup runbook

Two independent stores must be backed up **together** — a Postgres snapshot without the
matching MinIO objects (or vice-versa) is inconsistent.

1. **Postgres** — logical dump (metadata + ciphertext blobs + wrapped keys):
   ```sh
   docker compose exec -T postgres pg_dump -U "$POSTGRES_USER" -Fc "$POSTGRES_DB" > yapstack-$(date +%F).dump
   ```
   For the disaster case, enable **PITR** (WAL archiving) on Postgres. PITR restores
   *data*, not schema — **additive-only migrations** are the actual safety lever against
   a bad migration.
2. **MinIO** (encrypted audio + snapshots):
   ```sh
   mkdir -p minio-backup
   docker compose run --rm --no-deps -v "$PWD/minio-backup:/backup" --entrypoint sh minio-init -c \
     'mc alias set yap http://minio:9000 "$MINIO_ROOT_USER" "$MINIO_ROOT_PASSWORD" &&
      mc mirror --overwrite "yap/$MINIO_BUCKET" /backup'
   ```
   `--no-deps` leaves the running storage alone. Without it, Compose would first replace it
   if the compose file has changed.
3. **Restore drill (do this monthly):** restore both into a scratch stack and confirm a
   client can log in, pull, and decrypt. A backup you have never restored is a guess.

After a real restore, open YapStack on every device. Each one notices, and sends back the
changes and recordings made since the backup. A password change, or a device added or removed
since then, has to be done again.

All backups are **already encrypted** at the content layer, but still store them
securely: they contain the wrapped vault keys and auth verifiers, which is enough to try
to guess a weak password.

### What restoring a backup does to connected devices

Stop the relay, restore **both** the database and the storage, and only then start it again.
Devices check their recordings as soon as it's back, and would upload everything that isn't
there yet.

Restoring takes the relay back to the moment of the backup. What happens next depends on the
app version on each device.

**Apps that recover from a restore** (the changelog entry is "Restoring your sync server from
a backup no longer loses changes") notice it by themselves. They catch up again and send back
the changes and recordings the relay lost. Open YapStack on every device after a restore, and
leave it open until sync has caught up. A change is lost only if no updated device that has it
ever syncs again.

**Older apps don't notice:**

- They **never send again** what the backup lost. It stays in their own library, and reaches
  the relay only if an updated device has it too.
- The relay gives new changes the numbers of the lost ones, so an older app can **skip other
  devices' new changes**.
- Sync shows **no error** and can say everything is up to date.

So update the app on every device, ideally before restoring. Keep the library of any device
that can't be updated: it may hold the only copy of a change.

With any version:

- Password changes, and devices added or removed since the backup, have to be done again.
- Some devices may be asked to sign in again.
- If you restore the relay **together with a computer that uses YapStack**, first open YapStack on
  your other devices and let them sync, before you write anything new on that computer. Apps up to
  1.0.0-alpha.15 can otherwise miss notes without an error.
- Use the newest backup you have. With PITR, recover to the last moment before the failure.
- Run drills on a separate stack, as above, not over a relay in use.

## Two-device onboarding

The first device creates the account (**Settings → Sync → No, set up
sync**) and must record the recovery code it is shown once. On every later device
choose **Yes, add this computer** and sign in with the same email and password (the app proves it holds its own device key at the
same time), then **waits for approval**: one of your existing devices shows "Approve new
device"; compare the device fingerprint and the security code on both screens, then
approve. Only then can the new device turn sync on. From Settings → Sync a signed-in
device can also **turn sync off** without signing out, **change the password** (every
other device is asked to sign in again), and **remove** another device (it loses relay
access and must be approved again to rejoin). If the password is lost, the **recovery
code** signs a device in and, when no other device is left, lets it re-admit itself to
the account. Every device
captures its local library and merges what the relay holds. Because all synced records
use random unique IDs, two **independently-grown** libraries merge as a lossless union —
nothing is overwritten. The full flow and its edge cases are specified in
[`SYNC_SPEC.md`](SYNC_SPEC.md) §5–§6.

**One rule: never copy a YapStack library between machines by hand** (e.g. copying the
database file to a second computer) and then sync both. Two copies of the *same*
library edited on both sides share record IDs, and the merge resolves each conflicting
field to one winner — the loser's edit is dropped silently. Sign the second machine in
and let sync populate it instead.

A snapshot-based bootstrap for very large libraries (relay history compaction) is a
written proposal (`docs/plans/RELAY_COMPACTION.md`), **not built** — current builds
always use the capture-and-merge path above.
