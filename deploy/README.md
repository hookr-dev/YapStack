<!-- SPDX-License-Identifier: AGPL-3.0-only -->
# YapStack relay — operator quick reference

This is the **operator runbook** for the self-hosted sync relay defined by
`docker-compose.yml` in this directory. It is a companion to the full narrative in
[`../docs/self-hosting.md`](../docs/self-hosting.md) (install, RLS/role hardening, reverse
proxy/TLS, two-device onboarding); read that first. This file covers the day-two
operational notes: **keeping the host awake**, the **port/env knobs**, **upgrading**, and a
**one-glance backup note**.

The relay is a **blind store** — ciphertext + opaque metadata only, no CRDT engine, no
outbound calls except to your own storage/database, no admin key. Self-host always
resolves to the maximum tier (`AllowAll`).

## Start / stop / status

```sh
cd deploy
cp .env.example .env        # then fill in the five blank secrets
docker compose up -d --build
docker compose ps           # all services healthy?
docker compose logs -f server
curl -s http://localhost:8080/health   # {"status":"ok"}
```

## Keep the host awake

The relay is only reachable while its host machine is **actually running**. On a Mac
serving as an always-on relay this bites in a specific way: closing the lid
(**clamshell**) or letting the machine idle into sleep **suspends Docker and drops every
in-flight connection** — clients then show "relay unreachable" even though nothing is
misconfigured. A host that sleeps on lid-close will silently stall sync for every
device until it wakes.

A relay host must be configured to **never sleep**:

- **macOS (recommended for a dedicated relay):** run under `caffeinate` or disable idle
  sleep outright.
  ```sh
  # Keep the system (and disk) awake indefinitely while the relay should serve.
  sudo pmset -a disablesleep 1        # never idle-sleep, even in clamshell (lid closed)
  sudo pmset -a sleep 0               # belt-and-suspenders: no system sleep
  # Or, non-persistently, hold wake for as long as this process lives:
  #   caffeinate -s docker compose up
  ```
  `disablesleep 1` is the one that matters for a **lidded** Mac mini/laptop relay: without
  it, clamshell mode sleeps regardless of `sleep 0`. Verify with `pmset -g`.
  To restore normal power behaviour: `sudo pmset -a disablesleep 0`.
- **Linux:** mask the sleep targets on a headless server —
  `sudo systemctl mask sleep.target suspend.target hibernate.target hybrid-sleep.target`.
- Do **not** rely on Docker's `restart: unless-stopped` to cover this. Restart policy
  resumes containers after a **daemon** restart; it does nothing while the **host** is
  asleep — the machine has to stay powered and awake.

Pair this with a reverse proxy + TLS (see the self-hosting doc) so a stable public
hostname survives the host's network hiccups.

## Port / env knobs

All configuration flows through the one `deploy/.env` (see `.env.example`). The relay
process itself reads a rendered TOML (`entrypoint.sh` writes it from these vars); there is
deliberately **no `[limits]` section and no admin key**.

| Env var | Default | What it controls |
|---|---|---|
| `YAPSTACK_HTTP_PORT` | `8080` | Host port published for the relay HTTP API. |
| `YAPSTACK_BIND_ADDR` | `0.0.0.0:8080` | In-container bind address the server listens on. |
| `MINIO_API_PORT` | `9000` | Host port for the MinIO S3 API (client blob upload/download). |
| `MINIO_CONSOLE_PORT` | `9001` | Host port for the MinIO web console. |
| `MINIO_API_BIND` | *(empty)* | Host address the S3 API port listens on. Empty = all of them, which devices on your network need. Set `127.0.0.1` when a proxy on this host fronts it. |
| `MINIO_CONSOLE_BIND` | `127.0.0.1` | Host address the console port listens on. |
| `MINIO_PUBLIC_ENDPOINT` | `http://localhost:9000` | Public URL baked into presigned audio/snapshot URLs — set to your TLS storage hostname behind a proxy. |
| `MINIO_ENDPOINT` | `http://minio:9000` | Where the relay itself reaches MinIO, to check uploads and delete unused audio. |
| `MINIO_BUCKET` | `yapstack` | Bucket holding encrypted audio + bootstrap snapshots. |
| `DATABASE_URL` | `yapstack_app` DSN | Serving connection. Unset = compose serves as the non-owner `yapstack_app` role (migrations run as the owner in the one-shot `migrate` service); override only if you know why (see self-hosting doc). |
| `YAPSTACK_GC_ENABLED` | `true` | Audio-blob GC master switch (`1`/`true`/`on` vs `0`/`false`/`off`). |
| `YAPSTACK_GC_INTERVAL_SECS` | `86400` | Seconds between GC sweeps (one also runs shortly after boot). |
| `YAPSTACK_GC_GRACE_SECS` | `604800` | How long a blob must be unreferenced before GC may delete it. |
| `YAPSTACK_TRUSTED_PROXIES` | *(empty)* | Comma-separated reverse-proxy IPs. `X-Forwarded-For` is honored only when the connecting peer is listed; empty = fail-closed (XFF ignored, the peer is the rate-limit key). Set to the IP the relay sees your proxy connect from so per-client login/signup/push limits work behind TLS. |
| `YAPSTACK_SIGNUP_INVITE` | *(empty)* | Optional signup gate. Set = `POST /auth/signup` requires a matching `X-YapStack-Invite` header; empty = open. |
| `JWT_SECRET` | *required* | Signs session tokens. `openssl rand -hex 32`; refused under 16 characters. |
| `SERVER_PEPPER` | *required* | Auth-verifier pepper. `openssl rand -hex 32`. |
| `POSTGRES_USER` / `POSTGRES_PASSWORD` / `POSTGRES_DB` | *required* | Postgres owner credentials + database name. |
| `YAPSTACK_APP_PASSWORD` | *required* | Password for the non-owner serving role. |
| `MINIO_ROOT_USER` / `MINIO_ROOT_PASSWORD` | *required* | MinIO admin credentials (also the S3 signing key). |

Changing a port or endpoint is a `.env` edit + `docker compose up -d` (recreates only the
affected service). Changing `MINIO_PUBLIC_ENDPOINT` requires a server restart so new
presigns carry the new hostname.

## Upgrading, in one paragraph

Back up the database and the storage first (below), then `docker compose pull --ignore-buildable && docker compose build server
&& docker compose run --rm migrate && docker compose up -d server`. Migrations are
additive and re-run safe. Migrations `0010`–`0013` (device recovery, password change,
device removal, sign-in challenge) need no configuration, but **`0013` signs every device
out once** — each device asks for the password again and carries on — and raises the
relay's protocol version to **2**: app builds older than the relay can sign in but cannot
sync until updated, so update the apps right after the relay. The `0013` sign-out relies
on the migration running as a role that bypasses RLS (the compose default); see the
full note in [`../docs/self-hosting.md`](../docs/self-hosting.md#upgrading).

## Backup, in one paragraph

Back up **two stores together, or neither**: the **Postgres volume** (`postgres-data`) is
the entire encrypted corpus + wrapped keys + auth verifiers, and the **MinIO bucket**
(`minio-data`) holds the encrypted audio and bootstrap snapshots — a dump of one without a
matching copy of the other is inconsistent. Both are **already ciphertext**, so the
relay's backups can never expose note content; but the actual decryption keys live **only
on the clients** (each user's OS keychain / recovery code), never on the server — so a
relay restore brings back everyone's *encrypted* data, and each device re-derives its keys
locally. Losing both a user's password **and** their recovery code is unrecoverable by
design (true E2E; no server-side reset). See the full dump/mirror/PITR commands and the
monthly restore drill in [`../docs/self-hosting.md`](../docs/self-hosting.md#backup-runbook).
