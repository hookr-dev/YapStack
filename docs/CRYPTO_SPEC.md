# YapStack Cryptography Specification (v1)

> **Status:** Normative. This is the single source of truth for all cryptographic
> primitives, parameters, byte layouts, and known-answer test (KAT) vectors used
> by YapStack sync. No server, sync-runtime, or share-viewer code may be written
> against constructions not specified here.
>
> **Scope:** One spec, two stacks. The Rust desktop client (`crates/yapstack-sync`,
> `apps/desktop/src-tauri`) implements this today and **MUST** pass the KAT vectors
> in §13 in CI. The JS/WASM share-viewer (planned; not yet in-tree) **MUST**
> implement byte-for-byte identical constructions and reproduce the same vectors
> before it ships — divergence means shares/audio/changesets that do not decrypt
> cross-platform, which is a release blocker.
>
> **Authority:** All choices below were fixed by prior adversarial review; they are
> normative and **MUST NOT** be relitigated in implementation without a new review
> round. Sections marked LOCKED additionally require a spec amendment (with its own
> review) before any change.
>
> **Keywords** MUST / MUST NOT / SHOULD / MAY are RFC 2119.
>
> **References to `architecture §N`** (here and in code comments) point at the original
> sync architecture decision report, which is not in this repository. The system as
> built, and a table mapping those section numbers, is [`SYNC_SPEC.md`](SYNC_SPEC.md)
> (§13); its §14 lists every place the implementation departs from this spec (e.g. the
> §10 session store on Windows, the unimplemented §4.3/§4.4 flows, the §7.5 recovery
> gap). This spec stays normative for every construction it defines.
>
> **Partly built:** §16 (vault-key rotation and a replaceable recovery code, amendments A13 and
> A14), owner-ratified 2026-12-28. Its status note says which parts. §15 (device pairing, A11)
> shipped in 1.0.0-alpha.15.

---

## 0. Threat model (one paragraph, so the rest is legible)

The server is an **honest-but-curious, potentially-compromised blind relay**. It
sees ciphertext, random IDs, KDF salts, wrapped keys, and version metadata — never
plaintext content, never a password, never any unwrapped key. It does see `auth_key`
each time a password is used to sign in: that value is enough to sign in to the relay,
and it lets whoever holds it guess a weak password offline (§3.3). Writers are **multiple offline devices** for the same account that
reconcile via a CRDT (cr-sqlite) and may encrypt concurrently without coordination
— so **nonce-collision resistance across independent devices is a first-class
requirement**, not an afterthought. An attacker may (a) dump the server DB, (b)
tamper with or reorder stored blobs, (c) roll back to an older stored blob, (d)
substitute one ciphertext for another. The design defends all four.

---

## 1. AEAD — the one content cipher

### 1.1 Primitive (LOCKED)

**All content encryption uses `XChaCha20-Poly1305` (IETF, 24-byte / 192-bit
nonce).** This covers changesets, audio blobs, shares, and every wrapped key.

**`AES-GCM` is FORBIDDEN for all multi-writer surfaces.** Rationale: AES-GCM has a
96-bit nonce; with multiple offline devices generating random nonces under a shared
key, birthday-bound nonce reuse is reachable, and GCM nonce reuse is catastrophic
(reveals the auth key → full forgery). XChaCha20-Poly1305's 192-bit random nonce
makes accidental collision cryptographically negligible (collision probability
< 2⁻⁹⁶ even at 2⁴⁸ messages), which is the property the offline-multi-writer model
requires.

### 1.2 Nonce generation (LOCKED)

- Every seal draws a fresh **24-byte nonce from a CSPRNG** (§11).
- Nonces are **random, never counter-based** (counters cannot be coordinated across
  offline devices). Random 192-bit nonces are collision-safe without coordination.
- A nonce is **never reused** for a different plaintext under the same key. Because
  every data key is single-use per item (§4), the practical reuse surface is a
  single (key, message) pair.

### 1.3 Sealed-envelope byte layout (LOCKED)

There are exactly **two** envelope shapes. Both begin with a version byte for
future agility (§11).

> **Version byte is authenticated (LOCKED).** The 1-byte envelope version is stored
> in the clear at the front of the blob (a decryptor must read it before it has a
> key), but it is **also bound as the FIRST AAD field** of every seal (§5.2). It is
> therefore covered by the AEAD tag — a tamper of the plaintext version byte makes
> `open()` fail. This closes the downgrade gap: "unknown version → quarantine" alone
> is insufficient once a *second* valid version exists (an attacker could flip
> `vN → v1` to force a deprecated construction). Because `v1` is bound into the tag,
> a flipped version simply fails authentication. See §5.2, §11.1, §5.3/§6.

**Standard envelope** — changesets, audio, synced settings:

```
sealed        = version(1) || nonce(24) || ciphertext(N) || tag(16)
                 ^0x01        ^XChaCha     ^ChaCha20 ct     ^Poly1305
                 └─ also bound as first AAD field (§5.2), authenticated by the tag
```

The AEAD library returns `ciphertext || tag` as one buffer; the layout is
`version || nonce || (ciphertext||tag)`. Minimum size = 1 + 24 + 0 + 16 = 41 bytes.

**Committing envelope** — shares and every wrapped-key blob (vault-key wraps,
recovery wraps, data-key wraps):

```
committing    = version(1) || commitment(32) || nonce(24) || ciphertext(N) || tag(16)
                 ^0x01        ^HKDF commit      ^XChaCha     ^ct              ^tag
                 └─ also bound as first AAD field (§5.2), authenticated by the tag
```

Minimum size = 1 + 32 + 24 + 0 + 16 = 73 bytes.

### 1.4 Key-committing construction (LOCKED) — required for shares & wrapped keys

Poly1305 (like all polynomial-MAC AEADs) is **not key-committing**: a ciphertext can
be crafted that decrypts successfully under two different keys. For shares (attacker
supplies both ciphertext and key-in-URL) and for wrapped keys (a malicious server can
swap wrapped blobs), this enables "invisible salamander"–class attacks. We therefore
wrap the AEAD in a **key-committing transform**.

**Construction: `UtC` (UNAE-then-Commit), the HKDF-derived commitment variant.**
Reference: Bellare & Hoang, *Efficient Schemes for Committing Authenticated
Encryption* (EUROCRYPT 2022), the `UtC` transform; and Albertini et al., *How to
Abuse and Fix Authenticated Encryption Without Key Commitment* (USENIX Security
2022). This is a **CMT-4-grade** transform, strictly stronger than
the Albertini "padding fix" (which is only compactly-committing); we adopt it
because shares are fully attacker-chosen.

> **A1 — precise commitment-level wording.** The 32-byte HKDF `commitment` is
> **key-committing (and nonce-committing**, since `salt = nonce`): it binds the
> envelope to exactly one `(K_root, nonce)` pair. **Full-context commitment** —
> also binding the ciphertext and the AAD (which includes the authenticated version
> byte, §5.2) — follows from *combining* the commitment with the Poly1305 AEAD tag:
> the commitment fixes the key and nonce, and the tag then fixes the
> `(ciphertext, aad)` under that fixed key. The composition (`UtC`) is what yields
> the CMT-4 property; neither piece alone does. The construction is sound; this note
> only makes the claim precise (the earlier phrasing loosely attributed full-context
> commitment to the HKDF commitment alone).

Given a root key `K_root` (a share key, recovery-wrapping key, or vault key) and a
freshly drawn 24-byte `nonce`:

```
okm(64)      = HKDF-SHA256(salt = nonce, ikm = K_root, info = "yapstack.commit.v1", L = 64)
commitment   = okm[0..32]        # prepended to the envelope
k_aead       = okm[32..64]       # the actual XChaCha20-Poly1305 key
# aad's FIRST field is the 1-byte version (§5.2, C1); the version byte is thus authenticated
ciphertext||tag = XChaCha20-Poly1305.seal(key = k_aead, nonce = nonce, pt, aad = LP(0x01, ...))
committing   = 0x01 || commitment || nonce || ciphertext||tag
```

`HKDF-SHA256` here is full RFC 5869 **Extract-then-Expand** (salt = nonce, so the
derivation is nonce-bound). Open recomputes `okm` from `K_root` and the envelope's
`nonce`, checks `commitment == okm[0..32]` in **constant time**, then AEAD-opens with
`k_aead` (whose `aad` re-includes the leading version byte, so a flipped version fails
the tag). A mismatch is a hard reject (quarantine, §11.3). Because `commitment` is a
32-byte PRF output over `(K_root, nonce)`, no second `(key, nonce)` can produce the
same envelope; combined with the AEAD tag over `(ciphertext, aad)` this binds the blob
to exactly one full context (A1 above).

> `info` string is the ASCII bytes `yapstack.commit.v1` = `796170737461636b2e636f6d6d69742e7631`.

### 1.5 Streaming AEAD envelope for audio — `yapstack.audio.stream.v1` (LOCKED)

> **Amendment (audio round-trip tranche, Judge-gated crypto review).** This section is
> **new, adversarially-reviewed crypto**. It defines the ONE audio blob format and
> **retires** the never-shipped whole-blob audio domain `yapstack.audio.v1` (§5.2). The
> retirement is safe *only* because **zero audio blobs exist in any deployment** (the
> `audio_blobs` / `audio_objects` tables are empty — the load-bearing invariant): there is
> no legacy ciphertext to migrate. This window closes the moment the first blob ships.

Audio blobs are large (the production library's largest single WAV is 599 MB). The
one-shot standard/committing envelopes (§1.3) take the whole plaintext as a single slice,
so constant-memory whole-blob sealing is **impossible** with them. Audio therefore uses a
**chunked STREAM** construction — **the maintained RustCrypto implementation
(`chacha20poly1305::aead::stream`, `StreamBE32` over XChaCha20-Poly1305); NEVER
hand-rolled.** It gives true **O(chunk) memory in both directions**, per-segment positional
binding via the counter, and last-block truncation detection.

**Blob layout (LOCKED):**

```
audio_blob = LP(wrapped_data_key)   # committing envelope §1.4/§4.2; wrap AAD binds identity (§4.2)
           || header                # version(1)=0x01 || chunk_size(u32be) || nonce_prefix(19)
           || seg_0 … seg_n         # STREAM segments; each = ct || tag(16); the last may be short

stream plaintext = original_audio_bytes   # the caller may prepend a 1-byte codec tag; opaque here
```

The **ciphertext hash that is content-addressed and uploaded is the whole `audio_blob`**
(from the leading `LP(wrapped_data_key)` through the last segment tag).

**Construction (LOCKED):**

- **Per-blob fresh random 32-byte data key** (§4), wrapped under `vault_key` with the
  committing envelope (§4.2) and stored as the leading `LP(wrapped_data_key)`.
- **Per-blob fresh random 19-byte `nonce_prefix`** (CSPRNG, §11.2). The per-segment nonce
  is `nonce_prefix(19) || counter(u32be) || last_flag(1)` — the 5-byte `StreamBE32`
  overhead — **assembled by the crate, never by us**. XChaCha's 24-byte nonce − 5 = 19.
- **Chunking:** `chunk_size` = **1 MiB plaintext per segment** (v1 constant, recorded in the
  header for agility). Each segment = `ct || tag(16)`; the last segment may be short. Memory
  bound: O(`chunk_size`) both directions, independent of blob size.
- **Last-segment discipline:** the final segment (even for an empty source — which yields
  exactly one last segment) is sealed with `encrypt_last` (`last_flag` set) and opened with
  `decrypt_last`. A **truncated** stream (dropped final segment) makes the previous
  `last_flag=0` segment be opened as `last_flag=1` → nonce mismatch → authentication
  failure. A **reordered / extended** stream shifts the counter → authentication failure.

**Header authentication (LOCKED):** the clear `header` (`version || chunk_size ||
nonce_prefix`) is passed as **AAD on every segment**, so header tamper (e.g. a `chunk_size`
flip) fails the first `open`. The version byte is the **first authenticated header field**
(C1 discipline, §5.2 / §11.1). A decryptor bounds `chunk_size` before allocating (a tampered
header cannot force an unbounded buffer).

**Identity binding at the wrap layer (LOCKED, D6):** identity is bound **only** on the
committing data-key wrap (§4.2), never inside the segments — so a `part_id` change never
requires re-encrypting content. A blob replayed under another tenant/session/part/epoch
fails at **unwrap**, before any segment is touched. See §4.2 and §5.2.

**Range access (documented, NOT v1):** the counter-addressable segments permit a future
ranged decrypt from segment boundaries. It is **explicitly not wired in v1** — v1 fetches
the whole blob before playing.

---

## 2. KDF — Argon2id, pinned client-side

### 2.1 Pinned client parameters (LOCKED, compiled into every client)

| Parameter | Value | Notes |
|---|---|---|
| Algorithm | **Argon2id** | hybrid; RFC 9106 |
| Version | **0x13** (19, v1.3) | never 0x10 |
| Memory (`m`) | **65536 KiB (64 MiB)** | |
| Iterations (`t`) | **3** | |
| Parallelism (`p`) | **4** | 4 lanes |
| Output length | **32 bytes** | feeds HKDF as the PRK |
| Salt | 16 bytes min, per-account, CSPRNG | server stores it; salt is not secret |

These parameters are a **compile-time constant** in both stacks. They are **NEVER
fetched from the server** — a server-supplied parameter is a downgrade vector (a
malicious relay could send `m=8, t=1` and make the auth verifier brute-forceable).
The server **MAY** store the per-account salt (it is not secret and is useless
without the password); it **MUST NOT** be able to influence `m/t/p/version/outlen`.

> **C3 — server salt-substitution / reuse (residual, documented; see §3.3).** The
> server *supplies* `salt_enc` to the client at login (§3.2). A **hostile** server can
> therefore substitute or **reuse a single fixed `salt_enc` across many accounts**,
> which enables **cross-user rainbow-table precomputation** against weak passwords —
> a precomputed `password → stretch` table then attacks every account sharing that
> salt at once (a path toward `password → master_key → E2E break` for weak passwords).
> Argon2id's cost only slows, it does not prevent, this once the salt is shared.
> **Mitigation (LOCKED for v1):** on **known devices**, the client **MUST cache its
> own `salt_enc` locally** (first-seen/TOFU) and **alert on any server-supplied
> mismatch** — a changed salt for an established account is treated as a
> tamper/downgrade signal, not silently accepted (§3.2, §3.3). This does not help a
> brand-new device (which has no cached salt), so cross-user salt reuse remains a
> **residual weakness of the v1 verifier flow, fully closed only by OPAQUE** (§3.3),
> where the server never chooses or sees a salt the client stretches under.

### 2.2 Hard client-side floor (LOCKED)

Both stacks embed a **floor check** that runs before any derivation and hard-fails
if the effective parameters are below `m=65536, t=3, p=4, v=0x13, outlen=32`. This
guards against a future config-loading bug or a tampered build re-introducing weak
params. Raising the floor in a later release is a normal versioned change (§11);
lowering it is forbidden.

### 2.3 Single Argon2 pass, then HKDF split (LOCKED)

We run **one** Argon2id pass (expensive) and split its output with **HKDF-SHA256
Expand** into an auth key and a master key, using **distinct `info` labels**. This is
the 1Password/Bitwarden split-KDF pattern and is strictly cheaper and no weaker than
two independent Argon2 passes with different salts, because the Argon2 output is a
uniformly-random 256-bit PRK and HKDF-Expand with domain-separated `info` yields
independent subkeys.

```
stretch(32) = Argon2id(password, salt_enc, m=65536, t=3, p=4, v=0x13, outlen=32)

auth_key(32)   = HKDF-SHA256-Expand(prk = stretch, info = "yapstack.auth.v1",   L = 32)
master_key(32) = HKDF-SHA256-Expand(prk = stretch, info = "yapstack.master.v1", L = 32)
```

- `salt_enc` is the single per-account Argon2 salt (there is **one** salt; separation
  is achieved by HKDF `info`, not by two salts — simpler and equivalent).
- HKDF here is **Expand-only** (RFC 5869 §2.3), because `stretch` is already a
  uniform 256-bit key (a valid PRK ≥ HashLen). No Extract step is needed or used.
- `auth_key` goes to the server at login (§3). `master_key` **never leaves the
  device** and only unwraps the vault key (§4).
- `info` strings (exact ASCII bytes):
  - `yapstack.auth.v1`   = `796170737461636b2e617574682e7631`
  - `yapstack.master.v1` = `796170737461636b2e6d61737465722e7631`

---

## 3. Auth verifier — the server never stores the sign-in credential

### 3.1 What the server stores (LOCKED)

The client sends `auth_key` (§2.3) — **not** the password, **not** `master_key` —
over TLS. `auth_key` is already a KDF output, but the server still **MUST NOT** store
it verbatim (a DB dump would then be a login-equivalent). The server stores a
**second hash**:

```
verifier = Argon2id(auth_key, server_salt, m=19456, t=2, p=1, v=0x13, outlen=32)
```

- `server_salt` ≥ 16 bytes, per-account, CSPRNG, stored alongside.
- Server params are **lighter than client params** (`m=19456 KiB, t=2, p=1`) on
  purpose: the client's stretch (§2) is what slows password guessing, and `auth_key`
  is 256 bits long, so nobody searches for it directly. It is **no harder to guess than
  the password it came from**, though. Someone with a database dump can test passwords
  against `verifier` or the password wrap, paying the client's Argon2id for each guess.

**Chosen second-hash primitive: Argon2id** (not bcrypt, not scrypt). Justification:
(1) bcrypt truncates inputs at 72 bytes and mangles embedded NUL bytes — hostile to a
32-byte binary `auth_key`; (2) using one primitive (Argon2id) across the whole
codebase shrinks the audit surface and reuses the same vetted library; (3) scrypt is
acceptable but offers no advantage here. Most of the cost of a guess is the client's
Argon2id, not this one.

### 3.2 Login / signup wire flow (LOCKED)

**Signup** (`POST /auth/signup`): client generates `salt_enc` (16 B), derives
`stretch → auth_key, master_key`, generates the vault key and its wraps (§4),
generates a `server_salt`-less payload (server picks `server_salt`), and sends:

```
{ email, auth_key(b64), salt_enc(b64),
  wrapped_vault_key_password(b64),      # committing envelope, §4
  wrapped_vault_key_recovery(b64),      # committing envelope, §6
  device_list(signed, §7) }
```

Server computes `verifier = Argon2id(auth_key, server_salt=fresh)`, stores
`{email, verifier, server_salt, salt_enc, wrapped_vault_key_password,
wrapped_vault_key_recovery, device_list}`. Server **discards `auth_key` immediately**
after computing `verifier` — it is never persisted.

> **C2 (first-device self-enrollment).** At signup the signing device **authors the
> initial signed roster itself**: it derives `devlist_sign_seed` from the fresh
> `vault_key` (§7.2) and signs a `device_list` containing exactly this one device,
> with `counter = 0` and **`vault_key_epoch = 0`** (§7.3). This is the account's
> first-bootstrap **TOFU anchor** (§7.4): no prior roster exists to compare against,
> so `epoch 0` is trusted on faith and all later rosters must strictly advance
> `counter`/`epoch` from it (§7.4, §7.5).
> **C3 (client caches its own `salt_enc`).** The signup device records the `salt_enc`
> it generated in local encrypted state as the first-seen baseline for §3.2 login
> mismatch alerting.

**Login** (`POST /auth/login`): two-round to avoid shipping the salt blindly.
1. Client → `{email}`; Server → `{salt_enc}` (the Argon2 salt; if email unknown,
   return a **decoy salt** derived deterministically as `HKDF(server_pepper, email)`
   to prevent account-existence oracles). **C3 mismatch check:** for a **known device**
   (one that has previously bootstrapped this account and cached its own `salt_enc`),
   the client **MUST compare** the served `salt_enc` against its locally cached value
   and **alert / refuse to proceed on mismatch** — a changed salt for an established
   account signals a hostile relay substituting a shared/reused salt for cross-user
   precomputation (§2.1). A first-time device has no cached salt and accepts the
   served one TOFU (the residual §3.3 closes only under OPAQUE).
2. Client derives `auth_key`, sends `{email, auth_key}`; server recomputes
   `Argon2id(auth_key, server_salt)` and compares to stored `verifier` in constant
   time. On success, server returns access JWT (15 min) + refresh (30 d, with
   rotation + reuse detection per architecture §5/§10; except for a lost reply, A12
   below), plus `salt_enc`,
   `wrapped_vault_key_password`, and the signed `device_list` for bootstrap (§7).

> **A10 — proof of possession at login and recovery (amendment to §3.2 and §7.5,
> owner-ratified 2026-09-16; implemented the same day, independent review recorded in the
> implementing commit).** As originally implemented, `login/finish` and `recover` took
> the device's `client_id` and `ed25519_pub` from the request and bound `client_id` into
> the tokens without any proof that the caller holds the matching private key; the
> relay's write gate (§7.5) keyed on that `client_id`. Anyone holding the **password**
> could therefore mint a token for **any** device's identity (ids are visible in the
> device index and the signed roster) and write as it. The amendment:
>
> 1. `POST /auth/login/begin` additionally returns a fresh 32-byte CSPRNG `nonce`
>    (base64), stored server-side bound to the lower-cased email, valid 5 minutes,
>    single-use, issued identically for unknown emails (no oracle).
> 2. `login/finish` and `recover` carry `nonce` and `proof`, where
>    `proof = Ed25519.sign(device_sk, LP("yapstack.login.pop.v1", nonce, client_id(16),
>    ed25519_pub(32), email_lower))` (§5 `LP`; strict verification, RFC 8032).
> 3. The relay consumes the nonce (delete-as-check: exactly one fresh row for this nonce
>    and this email) and verifies `proof` against the **stored** public key when a row
>    for `client_id` exists in the tenant — so presenting a different key, or a
>    `client_id` that belongs to another device, fails — and against the presented key
>    when the device is new. Failure is a uniform 401.
> 4. A request that names a device **without** a valid proof (an older client) is treated
>    as device-less: the token carries no `client_id`, nothing is enrolled, and every
>    write gate refuses it. The client **fails closed**: a relay that issues no nonce is
>    refused ("update the relay"), never silently downgraded to a device-less sign-in;
>    the relay's `protocol_version` is 2 from A10 on. A failed proof burns its nonce
>    (single attempt); a wrong password never reaches the proof, so password retries do
>    not. Every refresh family minted before A10 is revoked by the migration, so each
>    device signs in again with proof.
>
> Signup is unchanged (the first device authors the roster itself and has nothing to
> impersonate). Threat note: this restores the property the write gate assumed — that
> the `client_id` in a token names the device that holds the key listed in the roster —
> without touching the vault key or the roster construction.

> **A12 — a renewal whose reply was lost (amendment to §3.2). The owner ratified on
> 2026-12-28 that a device may ask again until its next renewal, with no fixed time limit.**
> Reuse detection as locked ends the sign-in at any second use of a refresh
> token. The relay commits a renewal before the device can save it, so a device that lost the
> reply, or slept before it arrived, was signed out as if its token had been copied. The
> amendment:
>
> 1. A spent refresh token MAY be shown again until its successor is renewed, or the spent
>    token itself expires. The relay returns the same successor, with the same `jti` and
>    expiry, and the original access token, even if that has run out. It MUST NOT issue a
>    fresh one.
> 2. Only while nothing in the family is revoked.
> 3. A successor returned this way is marked. Once a marked token is spent, rule 1 does not
>    apply to it: its second use ends the sign-in, at any time.
> 4. Every other second use revokes the family, as before. Sign-out, a password change, a
>    removal and a decline end the sign-in for a retry too.
> 5. A client that gets back an access token that has run out renews once more at once.
>
> What it costs: a copy of a spent token stays usable while the device is idle, as a copy of
> the current one already is, where before showing it ended the sign-in. The device's next
> renewal ends that. One use that is never followed by a renewal isn't noticed. It gives
> access to the relay as that device until the access token runs out, about 15 minutes. A
> change stream opened with it ends then too; an audio or snapshot link issued in that time can
> outlast it. It never gives the vault key, so the content stays encrypted. Two renewals in a
> row can't both lose their replies. SYNC_SPEC §5.8 has the details.

### 3.3 OPAQUE — documented upgrade path (NOT v1)

The above is a "salted second hash of a password-derived key over TLS" — it exposes
`auth_key` to the server at every password login, and a hostile relay could keep it.
This is accepted for v1 because `auth_key` is domain-separated from `master_key`:
capturing it does not **directly** yield the encryption key. What it does give is listed
below. The documented upgrade is an
**aPAKE (OPAQUE, RFC 9497 primitives / CFRG draft)**: the server never receives even
`auth_key`; login is a zero-knowledge proof of the password against a stored
envelope. Wire implications for the future: replace §3.2 round 2 with the OPAQUE
`KE1/KE2/KE3` triple, store the OPAQUE `registration_record` instead of
`{verifier, server_salt}`, and derive `master_key` from the OPAQUE `export_key`
instead of a second HKDF label. Envelope (§4) is unchanged. Flagged for the T006
reviewer as the known residual weakness of v1.

**Residual weaknesses of the v1 verifier flow (OPAQUE closes what a login exposes):**
1. **`auth_key` capture at login** — a fully-malicious relay sees `auth_key` on the
   wire. For relay access it is as good as the password: it signs in until the password
   is changed. It also allows **offline password guessing**: stretch a guess under
   `salt_enc` and compare. A correct guess yields `master_key` and, with the stored
   password wrap, the vault key and all content. A stolen database allows the same
   guessing without any capture (§3.1), and OPAQUE would not remove that. The protection
   is the password's strength and the cost of the client's Argon2id. Changing the
   password does not help against someone who already holds the old wrap (§4.3). The
   recovery code is random and long enough that it can't be guessed this way (§6).
2. **Server salt-substitution / cross-user salt reuse (C3, §2.1)** — because the
   server supplies `salt_enc`, a hostile relay can serve one fixed salt to many
   accounts to enable cross-user precomputation against weak passwords. Mitigated on
   **known devices** by the client-cached-`salt_enc` mismatch alert (§3.2); **not**
   mitigated for a brand-new device. OPAQUE removes the server's ability to choose or
   observe the salt the client stretches under, closing this fully.

---

## 4. Envelope scheme — master → vault → data keys

### 4.1 Key hierarchy (LOCKED)

```
password ─Argon2id+HKDF─▶ master_key ──unwraps──▶ vault_key (random 256-bit, per account)
                                                      │ wraps
                          ┌───────────────────────────┼───────────────────────────┐
                          ▼                            ▼                            ▼
                    per-changeset data key      per-audio-blob data key      per-share key (§8)
```

- `vault_key` = **32 random bytes (CSPRNG), one per account.** It is the only key
  that encrypts (via derived data keys) actual content.
- `master_key` (from the password) wraps `vault_key`. The **recovery code** (§6)
  independently wraps the same `vault_key`. Both wraps use the **committing
  envelope** (§1.4).
- Each changeset batch and each audio blob gets a **fresh random data key** (32 B),
  wrapped under `vault_key` (committing envelope) and stored **next to its
  ciphertext** in the encrypted payload. Rationale for per-item data keys: bounds
  nonce reuse to a single (key, message) pair and makes future selective re-wrap /
  rotation (§4.4) possible without re-encrypting content.

### 4.2 Wrapped-key format (LOCKED, versioned)

Every wrapped key is a **committing envelope** (§1.4) whose plaintext is the 32-byte
wrapped key and whose AAD is a domain string identifying the wrap type:

```
wrapped_vault_key_password = committing_seal(K_root = master_key, pt = vault_key,
                                             aad = LP("yapstack.wrap.vault.pw.v1"))
wrapped_vault_key_recovery = committing_seal(K_root = recovery_key, pt = vault_key,
                                             aad = LP("yapstack.wrap.vault.rec.v1"))
wrapped_data_key           = committing_seal(K_root = vault_key,   pt = data_key,
                                             aad = LP("yapstack.wrap.data.v1", epoch_u32))
wrapped_audio_data_key     = committing_seal(K_root = vault_key,   pt = audio_data_key,
                                             aad = LP("yapstack.wrap.audio.stream.v1",
                                                      tenant_id, session_id, part_id, epoch_u32))
```

`epoch_u32` = the vault-key rotation epoch (§4.4), big-endian, so a data key wrapped
under vault-key generation N cannot be silently reinterpreted under generation N+1.
`LP(...)` is the canonical length-prefixed encoding of §5.

> **Audio data-key wrap (LOCKED, amendment §1.5 / D6).** The per-audio-blob data key
> (§1.5) is wrapped with a **distinct** wrap domain `yapstack.wrap.audio.stream.v1` that
> **also binds the blob's identity tuple** `(tenant_id, session_id, part_id)` in addition
> to `epoch_u32`. `part_id` (not `part_index`) is the `session_audio_parts` row UUID (D6):
> the CRR rebuild strips `UNIQUE(session_id, part_index)`, so `part_index` can collide
> cross-device, but a CSPRNG UUIDv4 row id cannot. A blob addressed to a different
> tenant/session/part, or wrapped under a stale vault epoch, therefore **fails at unwrap
> before any segment is decrypted**. As with every wrapped key, `version` is the first AAD
> field (C1).

### 4.3 Password change (LOCKED, amended by A9)

Re-derive `master_key'` from the new password, re-wrap **only** `vault_key` under
`master_key'`, upload `{new auth_key, wrapped_vault_key_password'}`. **No content is
re-encrypted.** The recovery wrap is untouched. Server updates `verifier`, a fresh
`server_salt`, and the password wrap atomically.

> **A9 — `salt_enc` is RETAINED across a password change (amendment, owner-ratified
> 2026-09-10; implemented the same day).** The original text called for a fresh
> `salt_enc'`. That collides with C3 (§2.1/§3.2): every known device caches the
> account's `salt_enc` as its anti-substitution baseline and MUST hard-stop when the
> served salt differs, so a fresh salt would turn the next sign-in on every other device
> into a false "hostile relay" alarm, and there is no relay-independent channel to
> distribute a new salt. The salt's purpose is cross-user precomputation resistance, not
> separation between two passwords of one account; reusing it across a password change
> costs nothing (Argon2id over a different password under the same salt is an
> independent stretch). Therefore: the client stretches the NEW password under the
> EXISTING `salt_enc`, the server keeps `salt_enc` and replaces only `verifier` (fresh
> `server_salt`) and the password wrap, and every device's C3 baseline stays valid.
>
> **Authorization (`PUT /auth/password`).** The caller must be an ACTIVE device (§7.5
> write gate) and must EITHER re-authenticate by presenting the current `auth_key`
> (constant-time verified against the stored verifier — a stolen 15-minute access token
> alone cannot change the password) OR have authenticated with the recovery code on that
> device within the last 15 minutes (`devices.recovered_at`, stamped by `/auth/recover`,
> consumed atomically by the change — the forgotten-password case, where no current key
> exists). The endpoint is throttled on the authenticated per-(tenant, IP) bucket because it
> runs the server Argon2id.
>
> **What a password change does and does not do.** It stops future logins with the old
> password and makes the old password wrap useless in any future DB dump. It also revokes
> every OTHER device's refresh-token families, so a device enrolled with the leaked
> password loses relay access at that moment and every legitimate device is asked to sign
> in again with the new password. It is **not** cryptographic eviction: a device that
> already unwrapped `vault_key` keeps what it holds (E2E cannot take that back) and keeps
> its local data; removing its roster membership is §7.5's device-removal flow and
> retiring its key is §4.4 rotation. Residual: the 15-minute recovery waiver stays armed
> on the recovering device if the user declines to set a password; only a token stolen
> from that very device (which already holds the vault key) could use it.

### 4.4 Vault-key rotation (LOCKED — flow specified even though the UI ships later)

Rotation is required for **post-compromise remediation** (a device/vault key was
exposed) and for **future Teams member removal** (evict a departed member's access).
Flow:

1. Generate `vault_key' = 32 random bytes`; increment `vault_key_epoch` (a monotonic
   u32 stored in the signed device list, §7).
2. Re-wrap `vault_key'` under the current `master_key` and under the recovery key
   (both committing envelopes) and upload the new wraps.
3. Re-derive the Ed25519 device-list signing key from `vault_key'` (§7), bump the
   device-list `counter` and `vault_key_epoch`, re-sign the roster, upload.
4. **Re-wrap all per-item data keys** from `vault_key` to `vault_key'`. This may be
   lazy (a background pass) — new writes immediately use `vault_key'`; reads try
   `vault_key'` then fall back to a retained `vault_key` generation from an encrypted
   local keyring until the pass completes.

> **Honest caveat (for the reviewer and the ADR):** rotation re-establishes secrecy
> for **future** writes immediately, but any party who captured `vault_key` and the
> **old ciphertext** can still read that old content until the re-wrap **and a
> re-encrypt of the underlying content** completes. Full post-compromise remediation
> of *existing* content therefore requires re-encrypting content under fresh data
> keys, not merely re-wrapping. v1 specifies the key-rotation mechanism; the
> content-re-encrypt sweep is a documented follow-on and the rotation UI ships later.

> **A13 — rotation as it can be built (amendment, owner-ratified 2026-12-28; partly built, §16).** It
> changes the flow above:
>
> - **Step 2:** the wraps bind tenant and epoch (§16.2, amending §4.2 and §4.3; epoch 0 keeps the
>   v1 wraps). No device keeps the recovery code, so each rotation makes a new one (A14).
> - **Steps 1 to 3** reach the relay in one request and one transaction, after any removal.
> - **New:** each remaining device gets `vault_key'` in an envelope only it can open. The flow
>   above doesn't say how they get it.
> - **Step 4 is replaced.** Data keys are not re-wrapped. Earlier vault keys are kept in a keyring
>   sealed under the newest one, and stay accepted for reading (limits: §16.11).
>
> The caveat above stays true, except that there is no re-wrap to wait for.

---

## 5. AAD binding — canonical, length-prefixed, unambiguous

### 5.1 Canonical encoding `LP` (LOCKED)

AAD is the concatenation of **length-prefixed fields**. Each field is
`uint32_be(len) || bytes`. This is unambiguous regardless of field contents (no
delimiter can be forged by field data). Numeric fields are fixed-width big-endian
byte strings, then length-prefixed like any other field.

```
LP(f0, f1, ..., fn) = ( u32be(len(f0)) || f0 ) || ( u32be(len(f1)) || f1 ) || ...
```

Field wire types:

| Field | Wire type |
|---|---|
| `version` | **1 raw byte** (`0x01`) — the envelope version byte, C1 |
| `domain` | ASCII bytes (e.g. `yapstack.changeset.v1`) |
| `tenant_id`, `client_id`, `session_id`, `share_id` | UUID → **16 raw bytes** |
| `client_seq` | **u64 big-endian** (8 bytes) |
| `schema_version` | **u32 big-endian** (4 bytes) |
| `engine_version` | **u32 big-endian** (4 bytes), encoded `major*1_000_000 + minor*1_000 + patch` (cr-sqlite `0.16.3` → `16003`) |

### 5.2 Bound fields per surface (LOCKED)

**C1 — the 1-byte `version` (`0x01`) is the FIRST AAD field on EVERY surface** (both
standard and committing envelopes). It is the same byte written in the clear at the
front of the blob (§1.3), now also authenticated by the tag so it cannot be
downgraded. Wrapped-key AADs (§4.2) likewise gain `version` as their first field.

- **Changesets:**
  `AAD = LP(version, "yapstack.changeset.v1", tenant_id, client_id, client_seq, schema_version, engine_version)`
- **DB snapshots (R2 bootstrap — registry gap-fill, DOCUMENTS SHIPPED BEHAVIOR, not a change):**
  `AAD = LP(version, "yapstack.snapshot.v1", tenant_id, generation_u64)`, with the data-key
  wrap under its own domain `LP(version, "yapstack.wrap.snapshot.v1", epoch_u32)` (§4.2).
  `generation_u64` is big-endian. A snapshot is the seed device's compact CRR database
  file, sealed with the same two-envelope construction as a changeset (fresh random data
  key wrapped under the vault key, payload sealed under that data key) but bound to
  `generation` instead of `(client_id, client_seq)`; the distinct wrap domain keeps a
  snapshot data key from ever being opened as a changeset one. These are the AADs
  `crates/yapstack-sync/src/crypto.rs` has built since R2 shipped — recorded here because
  they were missing from this table, not newly specified.
- **Audio blobs (RETIRED — never shipped, amendment §1.5):**
  `AAD = LP(version, "yapstack.audio.v1", tenant_id, session_id)`. This whole-blob domain
  is **retired**: zero blobs were ever sealed under it (the empty-tables invariant). Audio
  now uses the streaming construction (§1.5): the segment AAD is the **clear header**, and
  identity is bound on the **data-key wrap** under `yapstack.wrap.audio.stream.v1` (§4.2),
  which carries `(tenant_id, session_id, part_id, epoch_u32)`. There is **no dual format**.
- **Shares:**
  `AAD = LP(version, "yapstack.share.v1", share_id)`
- **Wrapped keys (§4.2):**
  `AAD = LP(version, "yapstack.wrap.<...>.v1"[, epoch_u32])`

### 5.3 Seq-binding decision (LOCKED, documented)

The AAD binds **`client_seq`** (client-chosen, per-client-monotonic), **NOT** the
server-assigned `changeset_seq`. Reason: per architecture §7a the server assigns
`changeset_seq` **at commit**, so the client cannot know it at encrypt time; binding
it would force a decrypt-re-encrypt round-trip through the server, defeating the
blind relay. `(client_id, client_seq)` is globally unique (it is also the push
idempotency key), so binding it prevents an attacker from replaying tenant A's
changeset as tenant B's or reordering a client's own stream. The server
`changeset_seq` is a **dense commit-ordered cursor**; its integrity is protected by
TLS in transit and by the **completeness/anti-entropy endpoint** (architecture §7b),
not by the AEAD. This split is deliberate and is the correct trust boundary for a
blind relay.

### 5.4 Authenticated version is authoritative for §6 (LOCKED, C4)

The `schema_version` and `engine_version` bound into changeset AAD (§5.2) are
**authenticated**: they are exactly the values that produced a **successful
`open()`**. All **schema-desync quarantine and version-handshake decisions of
architecture §6 MUST key off these AAD-bound values, NOT** off the plaintext
`schema_version` / `engine_version` **metadata columns the server exposes alongside
the blob**. Those server-side columns are **untrusted hints** only (usable for
pre-decrypt routing/back-pressure, never for a trust decision): a blind-but-hostile
relay can set them to anything. The rule:

- Decrypt first; the version that authenticated is the truth.
- If the server's plaintext hint **disagrees** with the AAD-authenticated version of
  a blob that opened, treat the item as tampered → **crypto-quarantine** (§11.3) and
  surface a diagnostic; do **not** act on the hint.
- A blob that fails to open under the local engine's expected version follows the
  normal §6.3 schema-desync path; the authenticated version (once a candidate opens)
  tells you *which* gap.

This makes the AEAD tag — not the server's columns — the authority for every §6
version gate, consistent with C1 (the version byte itself is authenticated).

---

## 6. Recovery code

### 6.1 Generation & format (LOCKED)

- **20 bytes (160 bits) from a CSPRNG**, ≥ 128-bit floor. **System-generated,
  NEVER user-chosen** (user-chosen = low entropy = server-side brute of the recovery
  wrap).
- Display: **RFC 4648 base32 (uppercase, no padding)** → 32 chars, shown in **8
  groups of 4** joined by `-`:
  `AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG-HHHH`. Input parsing is case-insensitive and
  strips hyphens/whitespace before base32-decode.
- Onboarding **MUST force** the user to record it (per architecture §4.3 / §11.1);
  the UI must state plainly that **lost password + lost recovery code =
  unrecoverable data** (there is no server-side reset in true E2E).

### 6.2 Deriving the recovery-wrapping key and recovery auth key (LOCKED)

The recovery code is already high-entropy (160 bits), so **no Argon2 pass is needed
or used** — Argon2 defends low-entropy secrets; a 160-bit random value is not
brute-forceable. The recovery code plays **two roles** — it *wraps* the vault key
(offline) **and** it *authenticates* to `POST /auth/recover` (online, so the server
will serve the recovery-wrapped blob, §3.1). These MUST use **domain-separated**
keys so the online auth token can never expose the offline wrap key. This exactly
mirrors the password path's `auth_key`/`master_key` split (§2.3): the password is
stretched then split; the recovery code is (no stretch needed) split. Derive **one
64-byte HKDF-Expand** over the locked `yapstack.recovery.v1` PRK and split it into two
32-byte blocks:

```
okm(64)              = HKDF-SHA256-Expand(prk = recovery_bytes_20, info = "yapstack.recovery.v1", L = 64)
recovery_key(32)     = okm[0..32]     # the vault-WRAP key (offline)
recovery_auth_key(32)= okm[32..64]    # the recovery AUTH key (online, → /auth/recover)
```

- **`recovery_key` = `okm[0..32]` is BYTE-IDENTICAL to the earlier 32-byte
  `HKDF-Expand(..., L=32)`** (HKDF-Expand block 1 = `T(1)` is the same first 32 bytes
  regardless of the requested output length, RFC 5869 §2.3). **The on-disk
  `wrapped_vault_key_recovery` is therefore UNCHANGED** — this ratification adds a
  second block, it does not alter the wrap. `wrapped_vault_key_recovery =
  committing_seal(recovery_key, vault_key, ...)` per §4.2 exactly as before.
- **`recovery_auth_key` = `okm[32..64]`** is the recovery-side analog of the password
  `auth_key`: the client sends it to `POST /auth/recover`, and the server
  **second-hashes it** into a stored `recovery_verifier` (Argon2id with the server
  params + a per-account `recovery_salt`, §3.1) and discards it — never storing the
  credential itself, never able to recover the code. It is a **distinct** value from
  `recovery_key`, so disclosing the online auth token (or its server-side verifier)
  reveals nothing about the offline wrap key.

HKDF here is Expand-only over the 160-bit input (acceptable: input entropy ≥ 128 bits,
the wrap is committing, and domain separation between the two blocks is provided by
HKDF's per-block counter). See §13.7 for the KAT.

### 6.3 Revocation caveat (LOCKED, documented)

"Revoking" a recovery code = generating a new one and overwriting
`wrapped_vault_key_recovery` on the server. **Caveat:** if the server (or an attacker
with server access) retained the *old* wrapped blob, the old recovery code can still
unwrap the vault key from that retained copy — client-side revocation is
**unenforceable against a malicious server**. The only true remediation is
**vault-key rotation** (§4.4), which makes every old *wrap* useless for future
content. **C5 caveat (do not overpromise):** rotation stops the old recovery code
from unwrapping the **new** `vault_key`, but by itself it does **NOT** remediate
**already-captured OLD content** — anyone who kept the old recovery wrap plus the old
ciphertext can still decrypt that old content until a **content re-encrypt sweep**
under fresh data keys completes (§4.4's honest caveat). The UI must therefore promise
no more than: "revoke = new code; the old code stops working via our client. To be
certain **against future** compromise, rotate the vault key (§4.4) — and note that
fully remediating **already-exposed** content additionally requires the re-encrypt
sweep described in §4.4, not rotation alone."

> **A14 — replacing the recovery code (amendment, owner-ratified 2026-12-28, §16.7).**
> "Overwriting `wrapped_vault_key_recovery`" becomes a defined operation. Wrap, recovery salt and
> verifier are replaced together, by an active device after an identity check, with a signature by
> its device key. The old code isn't needed. Every rotation also makes a new code. The caveat above
> is unchanged.

---

## 7. Device authorization & signed device list

### 7.1 Client identity (LOCKED)

- Each install generates a **fresh random `client_id` = UUID v4** (CSPRNG). Never
  derived from hardware, never reused across reinstalls.
- Each device generates an **Ed25519 device keypair** at first run; the private key
  is stored in the OS keychain (§10).

### 7.2 Device-list signing key (LOCKED)

The signed device list (roster) is signed with an **Ed25519 key derived from the
vault key** — so any device holding the vault key can author the roster, and rotating
the vault key rotates the roster authority (Teams eviction):

```
devlist_sign_seed(32) = HKDF-SHA256-Expand(prk = vault_key, info = "yapstack.devicelist.sign.v1", L = 32)
# Ed25519 keypair from this 32-byte seed (RFC 8032)
```

### 7.3 Signed device list (LOCKED)

The roster is a canonical structure signed by the vault-derived Ed25519 key:

```
device_list = {
  version: 1,
  tenant_id: UUID,
  vault_key_epoch: u32,          # bumped on rotation (§4.4)
  counter: u64,                  # STRICTLY MONOTONIC, bumped on every roster change
  devices: [ { client_id: UUID, ed25519_pub: 32B, label: str, added_at: rfc3339 }, ... ]
}
signature = Ed25519.sign(devlist_sign_seed, canonical_bytes(device_list))
```

`canonical_bytes` = `LP(§5)` over the fields in the order above (numeric fields
u32/u64 big-endian, arrays length-prefixed by element count then each element
length-prefixed). The server stores `{device_list, signature}` opaquely and serves
it on bootstrap; it cannot forge it (no vault key).

### 7.4 Anti-rollback (LOCKED)

- The **server records the highest `counter` it has ever accepted** and **rejects any
  uploaded roster with `counter ≤` stored** (prevents an attacker re-uploading an old
  roster to re-admit an evicted device).
- **Clients** reject a served roster whose `counter` is **lower** than the highest
  they have previously verified for this account (cached locally), and reject a
  `wrapped_vault_key_*` whose embedded `epoch` (§4.2) is **lower** than the roster's
  `vault_key_epoch` — this is the **wrapped-vault-key freshness / anti-rollback**
  guard: a malicious server cannot serve a pre-rotation wrapped vault key.
- **A different roster at the cached `counter` is rejected like an older one.** Two
  rosters with one counter can't both be the history this device saw.

> **Exception: a restore the user confirms.** A relay restored from a backup serves an
> older roster, or a different one at the cached counter. A client that refuses a roster
> at sign-in MAY let the user accept exactly that roster, once, after showing its devices
> and marking those that are not on the cached roster and those this device saw removed.
> A roster that brings back a removed device needs a separate, explicit confirmation. The
> accepted roster replaces the cached baseline. **Cost:** for that one decision the
> anti-rollback guarantee rests on the user's knowledge that the relay was restored. A
> relay that lies about a restore, and a user who believes it, can re-admit a removed
> device that still holds the vault key, which the relay could not do without the user.
> The same holds for "Forget this account on this device" (SYNC_SPEC §5.3), the way past a
> relay that was set up again: forgetting MUST NOT let a relay use a pretended reset to skip
> this prompt. Two rules hold at every sign-in (password, recovery code, pairing):
>
> - A roster with a device that any roster this install cached for the address and email
>   no longer had, in any tenant and whether forgotten or not, always gets this prompt and
>   its separate confirmation. The device's own key is the one exception. (Below: a device
>   that is still signed in.)
> - A forgotten cache still counts for the first roster of an account (counter 0, nil
>   tenant), which cannot show its account, and for a roster of the forgotten tenant. With
>   a password it also counts when the salt is the forgotten one, because a relay that serves
>   an old roster must serve the salt that unwraps its vault key. A recovery code unwraps the
>   vault key without the salt, so there the relay can choose tenant and salt freely, and
>   only the first rule protects a removed device.
>
> **A device that is still signed in** has no such prompt when it follows a key change (§16.5) or
> signs in again in place above epoch `0` with its key proven (§16.2). There, a removed device that
> is on the furthest roster this install saved for the same account doesn't count as removed: this
> install had already taken that roster. It still counts if that roster's devices aren't known, if
> it can't be tied to a key this install holds, or if two saved rosters contradict each other at
> that counter. Signing in after signing out, and pairing, always ask.
>
> A server that was really set up again and has moved past its first roster starts again
> from trust on first use once the user has forgotten the account. One still on its first
> roster gets the prompt. So does one whose earlier account wasn't forgotten, because its key
> is another one (§16.2).

> **A13 — how a changed vault key is checked (amendment, owner-ratified 2026-12-28; built
> without the keyring, §16.2).** The text above compares epochs, and speaks of the `epoch` embedded in a
> `wrapped_vault_key_*`. The §4.2 wraps embed none. A13 binds it into the wraps of every epoch above
> `0`. The anti-rollback check compares **keys**, not numbers: a sign-in that yields another vault key
> than the one this install last verified must also bring a keyring that contains that earlier key.
> Otherwise it is a restore that needs the separate confirmation.

> **C2 — first-bootstrap has no baseline: TOFU (LOCKED, documented).** The client
> rollback rejects above compare against a **locally-cached** highest
> `counter`/`vault_key_epoch`. A **fresh device performing its very first bootstrap
> (§7.5) has no such baseline**, so it cannot detect rollback on its own: a malicious
> server can serve a **self-consistent but STALE** `(roster, wrapped_vault_key)` pair
> — both from the same pre-rotation epoch, so the signature verifies and the embedded
> `epoch` is not "lower than" anything the new device knows — and thereby roll the new
> device back to a **pre-rotation `vault_key` epoch**. First bootstrap is therefore
> **Trust-On-First-Use (TOFU) for `vault_key_epoch`**; the accepted epoch is only an
> assumption, not a verified fact. This gap is **closed / self-healed** by the
> approval ceremony (§7.5): (a) the approving existing device holds the *true* current
> epoch and re-signs the roster with a **bumped `counter`/`epoch`**, re-anchoring the
> new device to the live epoch; and (b) an **out-of-band roster-fingerprint + epoch
> check** during approval lets a human catch a server that served a stale roster. A
> new device **MUST NOT** be treated as fully trusted (able to author rosters / do
> post-rotation-sensitive actions) until it has been through approval and observed a
> `counter`/`epoch` advance signed by an already-trusted device.

### 7.5 New-device bootstrap ceremony (LOCKED)

> A second way to add a device, by a one-time code, is specified in §15 (A11).

**First-device special case (self-enrollment).** The account's **first** device does
not run this ceremony — there is no existing device to approve it. At signup it
**authors the initial signed roster itself** (§3.2, C2): one device, `counter = 0`,
`vault_key_epoch = 0`. That epoch-0 roster is the account's TOFU anchor (§7.4); every
subsequent device joins via the ceremony below.

> **Bootstrap `tenant_id = nil` and re-anchor-at-first-approve (LOCKED, documented,
> accepted).** At signup the client does **not yet know its `workspace_id`** — the
> server assigns it and returns it in the signup response. The first device therefore
> signs the epoch-0 roster with **`tenant_id = nil` (all-zero UUID)** as a placeholder.
> This is **safe** because roster verification (§7.5 step 2, §7.4) checks the
> **signature** (authored by a vault-key holder) and the **`counter`/`epoch`**
> monotonicity — it does **NOT** predicate trust on `tenant_id` equality (the workspace
> binding is already enforced server-side: the RLS `tenant_id` comes only from the
> validated JWT, §5, never from the opaque roster the relay cannot read). The **true
> `tenant_id` is re-anchored at the first approval**: when an active device runs the
> ceremony below it re-signs the roster (bumped `counter`) and MAY populate the real
> `tenant_id`; because clients ignore the roster `tenant_id` for trust, no separate
> post-signup roster re-sign is required for correctness. Accepted as-implemented (a
> two-device account never depends on the bootstrap roster's `tenant_id`).

1. New device: fresh `client_id` (UUID v4) + Ed25519 keypair. Password login (§3.2)
   returns `salt_enc`, `wrapped_vault_key_password`, and the signed roster. The
   wrapped vault key and salts are inert without the password, so the server hands
   them out freely (architecture §4.4). **The new device treats the served
   `counter`/`vault_key_epoch` as TOFU (§7.4): it has no baseline, so it cannot yet
   know the server didn't hand it a stale pre-rotation pair.**
2. New device derives `master_key`, unwraps `vault_key`, verifies the roster
   signature and `counter`/`epoch` (§7.4). A valid signature only proves the roster
   was authored by *a* vault-key holder at *some* epoch — **not** that it is the
   *current* epoch.
3. **Device approval (added defense against a stolen password; also the TOFU
   self-heal):** the new device is **pending** until an **existing device** adds its
   `client_id` + Ed25519 pub to the roster, **bumps `counter` (and re-asserts the true
   current `vault_key_epoch`)**, re-signs, and uploads. The approving device holds the
   *live* epoch, so this **re-anchors the new device to the current epoch and
   self-heals** any stale roster the server fed it in step 1. Until approved, the new
   device is flagged pending and the relay sends it no content, sizes or counts (owner
   decision PD2, 2026-12-13; before that it could pull). It can read only the device list
   and the signed roster. Other devices surface "New device
   requesting access: <fingerprint>". This makes a password thief's silent new device
   **visible and excludable** rather than invisible. It is a rule the relay follows, not
   protection from the relay itself: the sign-in already unlocked the vault key. (Only when
   it signs in as a device. A sign-in that names none, §3.2 A10 item 4, shows up nowhere.
   The relay sends it no content either, but it has unlocked the vault key too, so a known
   password must be changed, not just watched for.)
   > **Server-side write gate (defense-in-depth).** The relay additionally rejects a
   > `PUT /devices/roster` unless the **caller's own device is `active`** (identified by
   > the `client_id` bound into its access token, never request-supplied). Membership is
   > still the client-verified signed roster (the relay is blind), but this stops a
   > **pending / unapproved caller** (or a stolen pending-device token) from overwriting
   > the roster (availability/DoS) or self-promoting via a crafted roster — an honest
   > device would reject such a roster on full verification anyway, and now the relay
   > refuses to store it at all. Signup is the bootstrap exception: it writes the FIRST
   > active roster directly (no active device exists yet).
4. **Out-of-band roster check at approval (LOCKED, C2).** During approval the
   **existing (already-trusted) device displays the current roster fingerprint AND
   `vault_key_epoch`**; the **new device displays what it received in step 1** and the
   human **compares both out-of-band**. A mismatch (different fingerprint or a lower
   epoch on the new device) means the server served the new device a **stale/rolled-back
   roster** — abort and re-fetch. This is the human check that closes the first-bootstrap
   TOFU rollback (§7.4): the approving device's live epoch is authoritative.
5. **Device fingerprint (display):** `SHA-256(ed25519_pub)` → first 10 bytes →
   RFC 4648 base32 uppercase → **4 groups of 4** (`AAAA-BBBB-CCCC-DDDD`), shown on
   both devices for out-of-band comparison during approval. The **roster fingerprint**
   (for the epoch check) is `SHA-256(canonical_bytes(device_list))` → first 10 bytes →
   same base32 4×4 grouping, displayed next to the `vault_key_epoch`.

> **A7 — recovery re-bootstrap (amendment, owner-ratified 2026-09-10; implemented the
> same day, independent review recorded in the implementing commit).** As implemented, a recovery-code
> sign-in (§6.2) on a device that is not already in the roster **enrols nothing**: the
> recovery token carries no `client_id`, the device is never listed, and the
> server-side write gate above (active callers only) refuses it a roster upload. A user
> whose only device is lost therefore has no path back into their own account. The
> amendment:
>
> 1. `POST /auth/recover` **also** carries the recovering device's `client_id`,
>    `ed25519_pub`, label and platform (exactly the `login/finish` enrolment fields). The
>    relay enrols an unknown device as `pending` (never demoting an existing row), binds
>    `client_id` into the issued tokens, and sets a one-shot server-side
>    **`devices.recovery_grant`** on that row. The grant lives in the device index rather
>    than in a token claim so it survives token refresh and cannot be minted by anything
>    but a successful recovery-code verification.
> 2. A `PUT /devices/roster` from a caller whose row carries `recovery_grant` is accepted
>    **once** even though the caller is pending, subject to every existing check plus
>    three strict ones: the counter MUST equal the stored `counter + 1` (409 otherwise),
>    the epoch MUST equal the stored epoch, the uploaded `active_devices` MUST include
>    the caller and MUST NOT name any device that is not already active in the index
>    (403 otherwise — the grant admits the caller, never a third party). The grant is
>    time-boxed (15 min) and scoped: `/auth/recover` stamps it only on a row of the SAME
>    account (a `client_id` enrolled elsewhere is refused with 409). On acceptance the
>    relay promotes the caller to `active` and clears the grant; promotion clears it on
>    every promoted row, and any later roster write by the caller clears its own.
> 3. The client signs that roster with the vault-derived key it just unwrapped (§7.2),
>    carrying forward the verified membership of the served roster and adding itself.
>    **Honest limit:** a recovering device that has never seen the account holds no
>    anchor, so this is a TOFU-grade signing (§7.4 C2) — a relay with DB write could
>    serve it a stale-but-valid roster and have it re-sign that membership at
>    `counter + 1`. A device that DOES hold an anchor for the account refuses a served
>    roster whose fingerprint differs from the anchored one at the same counter. The real
>    closer is vault-key rotation on recovery (§4.4), deferred; until then the security
>    code shown after recovery is the human check, exactly as at approval.
> 4. Human-visible: the roster fingerprint (security code) changes; any surviving
>    device observes a normal counter advance on its next status poll. Rotating the
>    vault key on recovery (so a lost device's key is retired) is deferred with §4.4.
>
> Threat note: a recovery code already yields the vault key, i.e. the authority to author
> rosters; this amendment removes a server-side refusal that protected nothing the code
> holder did not already have, and adds no new capability to a password-only attacker.
>
> **A13 (amendment, owner-ratified 2026-12-28; partly built, §16):** recovery keeps requiring the
> stored epoch and doesn't rotate by itself. After it, the app offers to remove devices the user no
> longer has, and that rotates.

---

## 8. Share keys

### 8.1 Scheme (LOCKED)

- Per share: **`K_share` = 32 random bytes (CSPRNG)**, independent of the vault key
  (a leaked share key exposes exactly one note, nothing else).
- Encrypt the note's rendered HTML/markdown with the **committing envelope** (§1.4,
  §1.3) under `K_share`, AAD = `LP("yapstack.share.v1", share_id)`. `POST /shares`
  uploads `{share_id, committing_ciphertext}`; the server stores ciphertext only.
- **Key-in-URL-fragment:** `https://yapstack.app/s/{share_id}#k={base64url(K_share)}`.
  The fragment (`#...`) is **never sent to the server** by browsers; the viewer reads
  it from `location.hash`, fetches ciphertext by `share_id`, decrypts locally.
- Committing AEAD is **mandatory** here (not optional): the attacker controls both
  the ciphertext (uploads it) and the key (in the URL), which is exactly the setting
  where non-committing AEAD breaks.

### 8.2 Share-viewer constraints (LOCKED)

- HTTP header **`Referrer-Policy: no-referrer`** on the viewer page (so the `#k=`
  fragment never leaks via `Referer` even on outbound links in rendered content).
- **No third-party JavaScript, no analytics, no external subresources** — the viewer
  is fully self-contained static assets; the fragment key must never be exfiltrable.
  Enforce with a strict **CSP** (`default-src 'self'`, no `connect-src` to third
  parties beyond the ciphertext origin).
- Rendered share content is sandboxed (no script execution from note bodies) and
  outbound links get `rel="noreferrer noopener"`.

---

## 9. Crypto parity across two stacks

### 9.1 Library choice (LOCKED, justified)

WebCrypto (`SubtleCrypto`) provides **neither XChaCha20-Poly1305 nor Argon2id**, so
the share-viewer cannot use it for these primitives.

- **JS / WASM (share-viewer):** **`@noble/ciphers`** (XChaCha20-Poly1305) +
  **`@noble/hashes`** (HKDF-SHA256, SHA-256, Argon2id) + **`@noble/curves`**
  (Ed25519). Chosen over `libsodium.js` for **supply-chain posture**: the noble
  libraries are **zero-dependency**, small, individually auditable pure-TS, audited
  (Cure53), and tree-shakeable — a far smaller and more legible trusted-code surface
  than a large emscripten libsodium blob. `libsodium-wrappers-sumo` is the documented
  fallback if a noble primitive is ever found lacking.
- **Rust (desktop client & sync runtime):** **RustCrypto** —
  `chacha20poly1305`, `argon2`, `hkdf` + `sha2`, `ed25519-dalek`. Pure-Rust, no C
  toolchain, audited, and — critically — **same-RFC implementations as noble**, so
  the two stacks converge on identical bytes. (`libsodium`/`sodiumoxide` is the
  fallback.)

Both stacks are **pure-implementation, RFC-conformant** (XChaCha20-Poly1305 draft-irtf,
Argon2id RFC 9106, HKDF RFC 5869, Ed25519 RFC 8032). Parity is **guaranteed by the
mandatory KAT vectors in §13**, which both stacks' CI **MUST** pass (architecture §15
"cross-platform crypto parity").

### 9.2 RNG requirements (LOCKED)

- **Rust:** `OsRng` (via `getrandom`) for all nonces, keys, salts, `client_id`,
  recovery codes. Never a userspace PRNG for key material.
- **JS/WASM:** `crypto.getRandomValues`. Never `Math.random`.

---

## 10. Key storage at rest

- The **vault key** and the **Ed25519 device private key**, when unwrapped, live in
  the **OS keychain**: **macOS Keychain / Windows Credential Manager**, accessed via
  the Rust **`keyring`** crate (`keyring-rs`) (or the Tauri `stronghold`/keychain
  plugin) — never the raw file system.
- Keys are **NEVER** written to `localStorage`, `sessionStorage`, IndexedDB, or
  plaintext SQLite. (E2E protects transit/server; local-at-rest is the separate
  concern of architecture §4.7 and is handled by the keychain, not by leaving keys in
  the CRR SQLite file.)
- Unwrapped keys in memory are wrapped in the **`zeroize`** crate's `Zeroizing<..>`
  and are **zeroized on lock / logout / process exit**. This guaranteed zeroization is
  **Rust-side only**.
- **A2 — JS/WASM has no guaranteed memory zeroization (honest statement).** The
  share-viewer runs in a JS engine with a garbage collector: `K_share` and any derived
  key material sit in GC-managed heap that the app **cannot reliably overwrite** —
  there is no portable `zeroize` equivalent, copies may be made by the runtime, and
  reclamation timing is not under our control. The viewer keeps `K_share` in a local
  variable only, never persists it, and **"drops `K_share` on navigation" is
  best-effort** (dropping the reference makes it *eligible* for GC; it does not
  scrub the bytes). We do not claim cryptographic erasure on the JS/WASM stack; the
  mitigation there is minimizing lifetime and never persisting the key (§8), not
  zeroization.

> **A8 — desktop session store as built (amendment, documents shipped behaviour,
> owner-ratified 2026-09-10).** Windows Credential Manager cannot hold the session blob
> (vault key + tokens + roster metadata), so the desktop client does **not** keep the
> unwrapped vault key as a keychain item directly:
>
> - **Release builds:** the keychain holds (a) `identity-v1` — `client_id` + the Ed25519
>   seed — and (b) `session-key-v1` — a random 32-byte XChaCha20-Poly1305 wrapping key.
>   The session JSON (containing the vault key and tokens) is sealed under that wrapping
>   key with the standard envelope, AAD `LP(version, "yapstack.session.store.v2",
>   epoch_u32)`, and written to `sync-session.enc` in the app config directory (owner-only
>   file mode on unix, atomic temp-file replace). Per-account anchors
>   (`account-anchor-v1:<sha256(server_url, email)>`) are keychain items holding only
>   public baselines (tenant id, epoch, `salt_enc`, roster counter and fingerprint).
> - **Debug builds:** a plaintext JSON dev file replaces every keychain call, because a
>   rebuilt unsigned binary makes macOS re-prompt on each read. The release path is the
>   only at-rest store that satisfies this section and MUST be exercised before shipping.
>
> Security posture is unchanged: the vault key is never in the webview, localStorage, or
> the plaintext SQLite file; the wrapping key never leaves the OS secret store; the
> epoch in the AAD gives the sealed file the §7.4 anti-rollback property.

---

## 11. Nonce discipline, versioning, failure handling

### 11.1 Version byte (LOCKED)

Every sealed envelope (standard and committing) starts with a **1-byte version**
(`0x01` for this spec). A decryptor **MUST** reject unknown versions (quarantine, not
crash). This is the forward-agility lever: a future AEAD/KDF migration bumps the
version byte and both stacks branch on it.

**C1 — the version byte is authenticated (LOCKED).** "Reject unknown versions →
quarantine" is **necessary but NOT sufficient** for downgrade resistance: once a
*second valid* version exists, an attacker could flip `vN → v1` (both known) to force
a peer onto a deprecated/weaker construction, and the "unknown version" check never
fires. Therefore the version byte is **also bound as the FIRST AAD field of every
seal** (§5.2) and is covered by the AEAD tag. A flipped version changes the AAD, so
`open()` fails and the item quarantines — downgrade to any prior version is an
authentication failure, not a silently-accepted directive. The plaintext leading byte
is used only to *select which open() to attempt*; the tag is what makes it
authoritative. All §6 version gates likewise trust the authenticated value (§5.4).

### 11.2 RNG (LOCKED)

Restated for emphasis: `OsRng`/`getrandom` (Rust), `crypto.getRandomValues` (JS) for
**every** nonce, key, salt, and ID. 192-bit random nonces per §1.2.

### 11.3 Decrypt-failure handling (LOCKED)

A decrypt failure (bad tag, commitment mismatch, unknown version, malformed
envelope) is **skip-and-flag quarantine, NEVER a halt of the pull cursor.** The
runtime moves the offending item to a local **crypto-quarantine** record (distinct
from the schema-desync `pending_changes` quarantine of architecture §6.3),
increments the pull cursor past it, surfaces a diagnostic, and continues. Rationale:
a single corrupt/tampered blob must not deadlock a device's entire sync. Quarantined
items are retryable (e.g. after a key-state change or vault-key rotation).

---

## 12. Parameter & label registry (single reference table)

| Constant | Value |
|---|---|
| AEAD | XChaCha20-Poly1305 (192-bit nonce) |
| Nonce length | 24 bytes (random, CSPRNG) |
| Tag length | 16 bytes |
| Standard envelope | `0x01 \|\| nonce(24) \|\| ct \|\| tag(16)` |
| Committing envelope | `0x01 \|\| commit(32) \|\| nonce(24) \|\| ct \|\| tag(16)` |
| Audio stream envelope (§1.5) | `LP(wrapped_data_key) \|\| header(24) \|\| seg_0…seg_n`; `header = 0x01 \|\| chunk_size(u32be) \|\| nonce_prefix(19)`; `seg = ct \|\| tag(16)` |
| Audio STREAM primitive | `StreamBE32` over XChaCha20-Poly1305; segment nonce `nonce_prefix(19) \|\| counter(u32be) \|\| last_flag(1)` |
| Audio chunk size | 1 MiB plaintext/segment (v1 constant, in header) |
| Argon2id (client) | m=65536 KiB, t=3, p=4, v=0x13, out=32 |
| Argon2id floor (client) | ≥ m=65536, t=3, p=4, v=0x13, out=32 |
| Argon2id (server verifier) | m=19456 KiB, t=2, p=1, v=0x13, out=32 |
| KDF split (password) | Argon2id → HKDF-SHA256-Expand → `auth_key` / `master_key` (§2.3) |
| Recovery code | 160-bit CSPRNG, base32, 8×4 groups |
| Recovery split (§6.2) | HKDF-SHA256-Expand `yapstack.recovery.v1` L=64 → `recovery_key` = `[0..32]` (wrap, unchanged) / `recovery_auth_key` = `[32..64]` (auth → `/auth/recover`) |
| Signing | Ed25519 (RFC 8032) |
| Fingerprint | base32(SHA-256(pub)[..10]), 4×4 groups |
| `info` yapstack.auth.v1 | `796170737461636b2e617574682e7631` |
| `info` yapstack.master.v1 | `796170737461636b2e6d61737465722e7631` |
| `info` yapstack.commit.v1 | `796170737461636b2e636f6d6d69742e7631` |
| `info` yapstack.recovery.v1 | `796170737461636b2e7265636f766572792e7631` |
| `info` yapstack.devicelist.sign.v1 | `796170737461636b2e6465766963656c6973742e7369676e2e7631` |
| Domain yapstack.changeset.v1 | `796170737461636b2e6368616e67657365742e7631` |
| Domain yapstack.audio.v1 (**RETIRED**, §1.5) | `796170737461636b2e617564696f2e7631` |
| Domain yapstack.audio.stream.v1 | `796170737461636b2e617564696f2e73747265616d2e7631` |
| Wrap domain yapstack.wrap.audio.stream.v1 | `796170737461636b2e777261702e617564696f2e73747265616d2e7631` |
| Domain yapstack.snapshot.v1 (§5.2, shipped) | `796170737461636b2e736e617073686f742e7631` |
| Wrap domain yapstack.wrap.snapshot.v1 (§5.2, shipped) | `796170737461636b2e777261702e736e617073686f742e7631` |
| Domain yapstack.share.v1 | `796170737461636b2e73686172652e7631` |
| Login PoP domain yapstack.login.pop.v1 (A10) | `796170737461636b2e6c6f67696e2e706f702e7631` |
| Wrap domain yapstack.wrap.vault.pw.v2 (A13) | `796170737461636b2e777261702e7661756c742e70772e7632` |
| Wrap domain yapstack.wrap.vault.rec.v2 (A13) | `796170737461636b2e777261702e7661756c742e7265632e7632` |
| Wrap domain yapstack.wrap.vault.keyring.v1 (A13) | `796170737461636b2e777261702e7661756c742e6b657972696e672e7631` |
| `info` yapstack.rotate.psk.v1 (A13) | `796170737461636b2e726f746174652e70736b2e7631` |
| Prologue domain yapstack.rotate.envelope.v1 (A13) | `796170737461636b2e726f746174652e656e76656c6f70652e7631` |
| Signature domain yapstack.rotate.v1 (A13) | `796170737461636b2e726f746174652e7631` |
| Signature domain yapstack.recovery.replace.v1 (A14) | `796170737461636b2e7265636f766572792e7265706c6163652e7631` |

---

## 13. Known-answer test vectors (KAT)

> **Provenance:** the hex values below were generated and roundtrip-verified with the
> **RustCrypto** reference stack (`argon2` 0.5.3, `chacha20poly1305` 0.10.1,
> `hkdf` 0.12.4, `sha2` 0.10.9) during authoring of this spec — they are **real, not
> placeholder**. Both stacks' CI **MUST** reproduce every value below (the JS/`@noble`
> stack proving parity is a T007 CI bring-up deliverable). All inputs are fixed for
> determinism; production nonces/salts/keys are random per §11.
>
> **C1 regeneration (T006b):** vectors §13.4 and §13.5 were **regenerated** after the
> version byte became the **first AAD field** (§5.2). Both were re-sealed and
> re-opened in-process with the RustCrypto stack (`open()` asserted to succeed) before
> being copied here — they are real, not fabricated. Only `ct||tag` (and the derived
> `sealed`/`committing` blobs and `aad`) changed; keys, nonces, plaintexts, and the
> HKDF commitment are unchanged.

### 13.1 Argon2id client stretch

```
password      (utf8) = "correct horse battery staple"
password      (hex)  = 636f727265637420686f727365206261747465727920737461706c65
salt          (ascii)= "yapstack-kat-salt-0001"
salt          (hex)  = 796170737461636b2d6b61742d73616c742d30303031
params               = Argon2id, m=65536 KiB, t=3, p=4, v=0x13, outlen=32
--- output ---
argon2id_out  (hex)  = 988d57444a7f6d69b1633090d270589b41ed7020809779bc49ecf98d3f714427
```

### 13.2 HKDF-Expand split (auth_key / master_key)

```
prk (= 13.1 out)     = 988d57444a7f6d69b1633090d270589b41ed7020809779bc49ecf98d3f714427
info_auth   (ascii)  = "yapstack.auth.v1"
info_master (ascii)  = "yapstack.master.v1"
--- outputs (HKDF-SHA256 Expand-only, L=32) ---
auth_key             = 49a406dc04cfc8a1be7ad8b26bced86c821af2858cb7f3c50841309ba5d95400
master_key           = 8932d4245ecca12346969e1f6840dd59f61a0209a5814e9866333e8b7768fdfe
```

### 13.3 Server second-hash (verifier)

```
input (= auth_key)   = 49a406dc04cfc8a1be7ad8b26bced86c821af2858cb7f3c50841309ba5d95400
server_salt (ascii)  = "yapstack-srv-salt-000001"
server_salt (hex)    = 796170737461636b2d7372762d73616c742d303030303031
params               = Argon2id, m=19456 KiB, t=2, p=1, v=0x13, outlen=32
--- output ---
stored_verifier      = 474aca96759afc64ab67eb261cb8cf315d73ebf433aed3f11dccb5c6c3fc040d
```

### 13.4 XChaCha20-Poly1305 seal/open with AAD (standard envelope)

> **C1 applied:** the 1-byte `version` (`0x01`) is the **FIRST AAD field**. Vectors
> below were regenerated after that change and are real, roundtrip-verified.

```
data_key             = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
nonce (24)           = a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7
plaintext (utf8)     = "the quick brown fox"
plaintext (hex)      = 74686520717569636b2062726f776e20666f78
--- AAD (changeset), LP(version, domain, tenant, client, client_seq, schema_v, engine_v) ---
  version (1)        = 01                 (C1: FIRST AAD field)
  domain             = "yapstack.changeset.v1"
  tenant_id (16)     = 11111111111111111111111111111111
  client_id (16)     = 22222222222222222222222222222222
  client_seq (u64be) = 000000000000002a   (= 42)
  schema_version(u32)= 00000007           (= 7)
  engine_version(u32)= 00003e83           (= 16003, i.e. cr-sqlite 0.16.3)
  aad (hex)          = 0000000101
                       00000015796170737461636b2e6368616e67657365742e7631
                       0000001011111111111111111111111111111111
                       0000001022222222222222222222222222222222
                       00000008000000000000002a
                       0000000400000007
                       0000000400003e83
  (aad concatenated) = 000000010100000015796170737461636b2e6368616e67657365742e76310000001011111111111111111111111111111111000000102222222222222222222222222222222200000008000000000000002a00000004000000070000000400003e83
--- outputs ---
ct||tag              = 31846f3dc628cdcf0a4f4ffb1e47cde05dc5e77a09e2dbf8629e1577b5f46df1657a3c
sealed (0x01||nonce||ct||tag) =
  01a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b731846f3dc628cdcf0a4f4ffb1e47cde05dc5e77a09e2dbf8629e1577b5f46df1657a3c
open with same key+nonce+aad -> plaintext (verified)
```

### 13.5 Committing seal roundtrip (wrapped-key / share)

```
K_root               = 404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f
nonce (24)           = 101112131415161718191a1b1c1d1e1f2021222324252627
wrapped plaintext(32)= 808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f
aad = LP(version, "yapstack.share.v1", "share-abc123")   (C1: version FIRST)
  version (1)        = 01
  aad (hex)          = 000000010100000011796170737461636b2e73686172652e76310000000c73686172652d616263313233
--- HKDF-SHA256 Extract+Expand(salt=nonce, ikm=K_root, info="yapstack.commit.v1", L=64) ---
okm (64)             = 33a7b8159b0f524b992f78fa8b65acafd3d85af85906fb6dbf789422e7d6cfbb4a89cea795fa8fea5176d82f41d715216fa5bef84a4ca710c2db1dd8dfd19f1b
commitment (32)      = 33a7b8159b0f524b992f78fa8b65acafd3d85af85906fb6dbf789422e7d6cfbb
k_aead (32)          = 4a89cea795fa8fea5176d82f41d715216fa5bef84a4ca710c2db1dd8dfd19f1b
--- outputs ---
ct||tag              = 358375100371384674ba02e3be7c96f582e12a620aa52a4266080d56491b94f513a00e7bdb093a3ba5bd8c9409df26e0
committing (0x01||commit||nonce||ct||tag) =
  0133a7b8159b0f524b992f78fa8b65acafd3d85af85906fb6dbf789422e7d6cfbb101112131415161718191a1b1c1d1e1f2021222324252627358375100371384674ba02e3be7c96f582e12a620aa52a4266080d56491b94f513a00e7bdb093a3ba5bd8c9409df26e0
open: recompute okm from K_root+nonce, constant-time check commitment, AEAD-open -> plaintext (verified)
```

> **Note on the commitment/k_aead unchanged, ct||tag changed:** the HKDF
> `okm`/`commitment`/`k_aead` depend only on `(K_root, nonce)`, so C1 does not move
> them; only `ct||tag` changes because the AAD now leads with the version byte.

### 13.6 Ed25519 device-list signature — Rust roundtrip in CI; pinned vector deferred

> The signing seed derivation (§7.2), canonical roster encoding (§7.3), and an
> Ed25519 sign/verify roundtrip run in CI today
> (`crates/yapstack-crypto/tests/kat.rs::kat_13_6_ed25519_roster_signature`,
> fixed message, tamper rejection asserted). A pinned fixed-input hex vector
> cross-checked against `@noble/curves` (JS) is deferred to the share-viewer
> tranche, alongside the JS stack itself. Deterministic Ed25519 (RFC 8032) makes
> this a stable KAT when generated.

### 13.7 Recovery split — `recovery_key` / `recovery_auth_key` (§6.2)

> **Real, roundtrip-verified.** Generated with the crate's own
> `yapstack_crypto::hkdf::expand` primitive (RFC 5869 HKDF-Expand-SHA256, the exact
> code production uses); block 1 was asserted byte-equal to
> `yapstack_crypto::kdf::recovery_key(recovery_bytes)` in the same run, proving the
> `L=64` expansion does not disturb the existing vault wrap. Both stacks' CI **MUST**
> reproduce these bytes.

```
recovery_bytes (20)  = 000102030405060708090a0b0c0d0e0f10111213
info (ascii)         = "yapstack.recovery.v1"
info (hex)           = 796170737461636b2e7265636f766572792e7631
--- HKDF-SHA256 Expand-only, L=64 ---
okm (64)             = 39684df2364fab3f87645c80ad59c9eec298ea212c84f3fbb7c49f303f6557c5
                       1e5ad1dbc106f5791bb28d514097f462fece2837b3b5a02b6708364d6655db8b
recovery_key   [0..32]= 39684df2364fab3f87645c80ad59c9eec298ea212c84f3fbb7c49f303f6557c5
recovery_auth_key[32..64]= 1e5ad1dbc106f5791bb28d514097f462fece2837b3b5a02b6708364d6655db8b
```

> **Note:** `recovery_key` above is byte-identical to what `HKDF-Expand(..., L=32)`
> produces (block 1 = `T(1)`), so `wrapped_vault_key_recovery` is unchanged by this
> ratification. `recovery_auth_key` (block 2 = `T(2)`) is the value the client sends to
> `POST /auth/recover`; the server second-hashes it (§3.1) into `recovery_verifier`.

### 13.8 Audio stream envelope (§1.5) — GENERATED

> **Real, roundtrip-verified.** No audio KAT existed before this amendment (§13.4 is
> changeset-domain and proves nothing about audio). These vectors were **generated** with
> this crate's own `yapstack_crypto::audio_stream` primitives (the exact code production
> uses) and asserted to reproduce + round-trip in
> `crates/yapstack-crypto/tests/audio_stream.rs`. All inputs are fixed for determinism;
> production data keys / nonce prefixes are random per §11. The JS/`@noble` parity vector
> is a Phase-4 share-viewer deliverable (the viewer does not play audio in v1).

**Segment vector** — 3 segments at `chunk_size = 8` (a short last segment):

```
data_key             = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
nonce_prefix (19)    = a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2
chunk_size (u32be)   = 00000008
plaintext (utf8)     = "the quick brown fox"   (19 bytes ⇒ segments 8 / 8 / 3)
plaintext (hex)      = 74686520717569636b2062726f776e20666f78
--- header (version || chunk_size || nonce_prefix), authenticated as AAD on every segment ---
header (24)          = 0100000008a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2
--- outputs (StreamBE32 / XChaCha20-Poly1305; each seg = ct || tag(16)) ---
header||segments      = 0100000008a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2
                        a60589414748d24e8126f11ca3b289b97fbacba45e5cd173   (seg0: 8ct+16tag)
                        5522e597d0230d16d836467d7038fe914a0d60ef3870bcc0   (seg1: 8ct+16tag)
                        2baff86b20d167fac830f13e3d0b35e3a294b0             (seg2: 3ct+16tag)
open with same data_key → plaintext (verified); drop seg2 → open fails (truncation);
swap seg0/seg1 → open fails (reorder)
```

**Data-key wrap vector** — committing envelope with the identity AAD (§4.2 / D6):

```
vault_key            = 404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f
audio_data_key (pt)  = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
wrap_nonce (24)      = 101112131415161718191a1b1c1d1e1f2021222324252627
identity tuple       = tenant_id=11..11(16) session_id=22..22(16) part_id=33..33(16) epoch=0
aad = LP(version, "yapstack.wrap.audio.stream.v1", tenant_id, session_id, part_id, epoch_u32)
--- output (committing: 0x01 || commit(32) || nonce(24) || ct(32) || tag(16) = 105 bytes) ---
wrapped_data_key     = 0133a7b8159b0f524b992f78fa8b65acafd3d85af85906fb6dbf789422e7d6cfbb
                        101112131415161718191a1b1c1d1e1f2021222324252627
                        b503f59083f1b8c6f43a82633efc16750261aae28a25aac2e6888dd6c99b1475
                        08f87190c05d4310c20760a359fd19fc
unwrap under the same identity → audio_data_key (verified);
unwrap under a different part_id OR a different epoch_u32 → fails (identity/anti-rollback)
```

> **Note:** the `commitment`/`nonce`/`k_aead` of the wrap depend only on `(vault_key,
> wrap_nonce)`, so this vector's commitment (`33a7b8…cfbb`) matches §13.5's — only the
> `ct||tag` differs (different plaintext key and audio wrap AAD).

---

## 14. Compliance checklist for implementers (both stacks)

- [ ] XChaCha20-Poly1305 only; AES-GCM absent from the multi-writer path.
- [ ] Argon2id params are compile-time constants; no server-supplied KDF params; floor check present.
- [ ] Single Argon2 pass + HKDF split with the exact `info` strings in §12.
- [ ] Server stores `Argon2id(auth_key, server_salt)`, never `auth_key`, never the password.
- [ ] Committing envelope used for every wrapped key and every share; standard envelope for changesets.
- [ ] Audio uses the §1.5 STREAM envelope ONLY (`yapstack.audio.stream.v1`); the whole-blob `yapstack.audio.v1` domain is retired/unused; the per-blob data key is wrapped under `yapstack.wrap.audio.stream.v1` binding `(tenant_id, session_id, part_id, epoch_u32)`; the clear header is the per-segment AAD; STREAM is the maintained crate (`aead::stream`), never hand-rolled.
- [ ] AAD is `LP(...)` per §5 with the exact fields per surface; **`version` byte is the FIRST AAD field on every surface** (C1); `client_seq` (not server seq) bound.
- [ ] §6 version/quarantine gates key off the **AAD-authenticated** `schema_version`/`engine_version`, never the server's plaintext metadata columns (C4).
- [ ] Recovery code 160-bit CSPRNG, base32, forced capture; HKDF (no Argon2).
- [ ] Fresh UUIDv4 `client_id`; Ed25519 roster signed by vault-derived key; monotonic `counter` + `epoch` anti-rollback.
- [ ] Vault key + device key in OS keychain; `zeroize` on lock; never localStorage/plaintext SQLite.
- [ ] Version byte on every envelope AND authenticated as the first AAD field (C1); decrypt failure → quarantine, never halt the cursor.
- [ ] Client caches its own `salt_enc`; alerts on server-supplied mismatch for known devices (C3).
- [ ] First device self-enrolls (signed roster, epoch 0); new devices re-anchored via approval ceremony with out-of-band roster-fingerprint + epoch check (C2).
- [ ] All §13 KAT vectors reproduced in CI on both stacks (parity gate).
```

---

## 15. Device pairing (amendment A11)

> **Status: shipped for computers in 1.0.0-alpha.15** (build order and pull requests in §15.15).
> The owner made the decisions in §15.2, and the text includes the changes an external review
> asked for. "Today" in this section means before pairing. Claims are numbered PC1 to PC24 and
> tested in §15.13. Decisions are numbered PD1 to PD8 and listed in §15.2. None is open. Phones
> wait for §16 (PD8).

Pairing adds a device without typing a relay address, an email or a password. The device
the user already trusts shows a one-time code. The new device reads it. The new device then
shows a short number, the user types that number on the trusted device, and the trusted
device sends what the new one needs through an encrypted channel.

Names used below: **T** is the trusted device, **N** is the new device, and the **code** is
the QR or the pasted link. They carry the same bytes.

### 15.0 Problems with the starting direction

The agreed direction was: T shows a code with the relay address, a session id and a one-time
public key; N shows two digits; they are typed on T. Five parts of that needed changing or
need saying plainly.

1. **Digits taken straight from the channel do not work.** If someone can replace the code
   before N reads it, they can sit between the two devices and keep trying keys until both
   sides show the same digits. In a simulation of exactly this flow the attack succeeded
   300 times out of 300 against two digits, after about 100 tries each, and 20 times out of
   20 against four digits, in under two seconds each. The digits need a commitment step
   (§15.6). With it, the attack against two digits succeeded 184 times in 20,000, which is
   the 1 in 100 that chance gives. This draft also uses four digits everywhere (PD5).
2. **The scam is moved, not removed.** T never reads a code, so nobody can trick a
   signed-in device into admitting a stranger by scanning. The reverse is still possible: a
   stranger sends *their* code, or swaps it for the real one, and the user's new device joins
   the **stranger's** account. The digits do not help, because the stranger's device can
   ignore them. The relay can be the stranger's too, and since sign-up does not verify email
   addresses it can show the user's own address. No cryptography stops this. N therefore
   always asks a question that only the user's real T can answer (PD6).
3. **An unlocked computer becomes enough to add a device.** Today an attacker at an unlocked
   computer also needs the password. If a paired device needs no password, the check on T
   ("confirm it's you") is the only thing in the way. It is a security control and not a
   courtesy (PD1).
4. **"The code holds no key" is not quite true.** It holds a public key, and this draft adds
   a one-time secret (PD3). Accurate wording is: the code holds no password and nothing that
   unlocks your notes.
5. **"Nothing can be read before approval" means two different things.** With pairing it is
   enforced by cryptography: N has no key until the digits match. With a password sign-in
   it can only be a rule the relay follows, because the password already unlocks the vault
   key. A dishonest relay can ignore that rule (PD2).

### 15.1 What exists today, and what pairing replaces

| Today (§3.2, §7.4, §7.5) | With pairing |
|---|---|
| The user types the relay address, email and password on N | N reads the code. The user confirms the relay's address |
| N proves the password to the relay with `auth_key` | N never handles the password and sends no `auth_key` |
| N gets the vault key by unwrapping `wrapped_vault_key_password` | T sends the vault key through the channel after the digits match |
| N trusts the first salt, epoch and roster the relay serves (§7.4 C2, §3.3) | T sends those values. N rejects a relay that disagrees |
| The relay lists N as `pending`, and T finds it there by fingerprint | T learns N's key from the channel. N is not on the relay until T enrols it |
| The user compares 16 characters on both screens and ticks a box | The user types four digits |
| A `pending` device can download the account's ciphertext, and it already holds the vault key | N has no key and no relay access until it is enrolled |

Signing in with the password, approving by comparing codes (§7.5) and recovering with the
recovery code (A7) all stay. Pairing is a second way in. The app never switches from one to
the other by itself.

### 15.2 Decisions

**Decided by the owner, 2026-12-13.**

| # | Question | Decision and reason |
|---|---|---|
| **PD1** | Does a paired device need the password, and if not, what protects T? | **No password on N, provided T makes an identity check that can't be skipped: a fingerprint or face, or the account password.** Each half depends on the other. Asking for the password on N would mean typing it into a device that was just pointed at a relay by a code, and a relay that receives `auth_key` can test guesses for weak passwords. The computer's login password or PIN must not count, because someone who watched it being typed would pass. **What this means in practice:** on Windows, and on a Mac without Touch ID, "no password" means typing it on the old computer instead of the new one. Windows can change only if a test shows its system prompt can be limited to biometrics. |
| **PD2** | Can a device read anything before approval? | **No.** Pairing gives this by construction. For password sign-ins the relay must also refuse reads from devices that are not active. This reverses that part of the 2026-09-10 decision in SYNC_SPEC §15.B, and replaces "may pull/read" in §7.5 step 3 once it is built. It is accepted on its own, and its relay change does not wait for the rest of this section. The app must not describe it as protection from the relay itself. |
| **PD8** | Must key rotation (§4.4) and a replaceable recovery code ship first? | **Pairing for computers may ship before them. Phones must wait for both.** Phones are lost more often, and phone sync does not exist yet, so this delays nothing. See §15.10. |

**Settled by this design.** These change only if review finds a fault.

| # | Decision | Reason |
|---|---|---|
| **PD3** | The code carries a one-time secret as well as the public key | A recording of the pairing then stays safe even if X25519 is broken later, as long as the recorder never saw the code. Everything else the relay stores depends only on symmetric keys and hashes for its secrecy, so without this, pairing would be the first place where breaking X25519 exposes the vault key. It costs 32 bytes |
| **PD5** | Four digits, for a scan and for a link. This changes the two digits of the starting direction | Two more key presses turn 1 in 100 into 1 in 10,000. It matters most when a replaced code is read many times: 60 readings succeed 45% of the time against two digits and 0.6% against four. One length also removes the need for the code to say how it was delivered |
| **PD6** | N always asks before sync can start, whether or not it has notes: "Open YapStack on your other computer. Does its device list show **[this device's name]** with the number **1735**?" | It is the only check on joining a stranger's account apart from the relay's address, which a stranger can make look right. A name alone does not prove anything, because the user's other computer may already list a device with that name. The number comes from this pairing only. A new computer without notes needs it too, because everything written there later would go to the stranger |
| **PD7** | A paired device can sign in with its device key once, within 10 minutes of enrolment | A permanent device-key sign-in would let every device back in after a password change, which is meant to sign them out (A9) |

PD4 is now part of PD1. Below, **identity check** means the check described there. T makes it
once, after the digits match and before it adds the device (§15.4 step 10). It is tied to that
session and to N's key, so an Add device window that is left open gives nothing away.

A fingerprint or face counts only if the set enrolled on the computer is the one T has saved,
because someone who knows the login password can add their own. T saves that set when the user
signs in with the password or the recovery code, when they create a new account, and when a
paired device is confirmed (§15.4 step 14). If nothing is saved, for example after an update
from an older app, or the set has changed, T asks for the account password and then saves the
set. A password that doesn't open T's vault key saves nothing, whatever the relay answered.

### 15.3 The code

```
code_bytes = LP(code_version(1) = 0x01,
                relay_url,              # at most 255 bytes, in the one accepted form (below)
                session_id(16),         # CSPRNG, made by T
                t_pub(32),              # X25519 public key, made for this session only
                code_secret(32))        # CSPRNG, made for this session only (PD3)

code_text  = "YAPSTACK-PAIR-1." || base64url_nopad(code_bytes)
```

- The code holds no email, password, account id, token, vault key or recovery code.
- Everything in it except the relay address is new for each code and never reused.
- `code_text` is deliberately not a URL. There is no registered scheme, so no web page or
  other app can open the pairing screen. A chat app has nothing to preview, and a click
  cannot send it to a browser. N accepts it only from its own scanner or its own paste box.
- **The relay address has one accepted form.** It is what a standard URL parser (WHATWG, the
  same one the app's HTTP client uses) writes for it, without the final slash: `https` or
  `http`, the scheme and host in lower case, a host with other letters in its ASCII form
  (`xn--`), no final dot on the host and no default port. A path may hold only letters,
  digits, `-`, `.`, `_`, `~` and single slashes, so percent-encoding and empty segments are
  refused. This gives one relay one text.
  A user name or password, a query, a fragment and a backslash are refused, because they can
  make an address look like another one.
- **T converts its saved address to that form** when it makes a code, so an address saved with
  capital letters, a non-ASCII host, a final dot or a default port works. The result names the
  same server.
  If the address can't be converted, T makes no code and says what is wrong with it, for
  example "The relay address contains a user name or password. Save it without them."
- N does not convert anything. It rejects an address that is not in that form already. It
  shows the host that the parser found, not its own reading of the text, and an international
  host in its ASCII form, so that a look-alike letter is visible. The port is shown with it
  when it is not the default one, and the path when there is one, because another port or path
  can be another person's relay. T shows the same text.
- **`http` is allowed** for now, as in the password sign-in, because people run relays at home. Both
  devices then show the warning that #316 adds to the password sign-in, with the same words:
  "Others on the network can read your sign-in details over http://, so use https:// if you
  can." Someone who can watch that connection learns T's access token and N's whole
  sign-in, and so can do what the account's devices can do at the relay: fetch encrypted data,
  and send data that other devices reject. They can use those sign-ins themselves, and a sign-in
  they copied keeps working for as long as they renew it. If T checks the account password
  they also get `auth_key`, which signs in as that password does and lets them test guesses
  for it. With `auth_key` and a token they can also change the account password and remove
  devices, so the owner can lose access without anyone guessing the password. A weak
  password that they guess opens the vault key. They never get the vault key, the digits or
  any note from the pairing messages themselves. This choice can change to `https` only
  without changing anything else in this section.
- **Pairing requests follow no redirect,** on T or N. A redirect could send a token to another
  address than the one shown. A relay behind a proxy that sends `http` to `https` (often with
  308) then fails, although the password sign-in follows such a redirect. T says so before it
  makes a code: "Save the relay address with https://".
- N rejects unknown versions ("update this app"), extra bytes and wrong lengths. Each code has
  exactly one accepted text. The paste box may
  trim spaces around it, and nothing else is corrected. N sends nothing until the user
  accepts the relay shown.
- T refuses to make a code when its own relay address means "this computer", because no other
  device can reach it. The check uses the converted host: `localhost` and names under it, also
  with a final dot, every loopback address, `0.0.0.0` and `::`, and the same addresses written
  as IPv4-mapped IPv6.
- When T copies a link it SHOULD ask the system to leave it out of clipboard history, and
  clear the clipboard at the end of the session if it still holds that link. On Windows that
  takes two formats: `CanIncludeInClipboardHistory` for the history and
  `CanUploadToCloudClipboard` for copying to the user's other devices. Both are set to zero.
  This is best effort. Safety rests on the code expiring and working once.

### 15.4 Message flow, and what each side checks

Messages travel through a small mailbox on the relay (§15.8). N writes M1, M3 and M6, and T
writes M2, M4 and M5. Each slot can be written once.

A pairing belongs to one account key, the one T has in step 1: if T has another key or epoch at any
point before M5 is sealed, it stops and sends no grant.

| Step | Who | What happens | What is checked. Any failure ends the session |
|---|---|---|---|
| 1 | T | The user opens Add device | T is active in its own verified roster, sync is on, and the relay supports pairing |
| 2 | T | Makes `session_id`, the key pair, `code_secret` and a random `r_T(32)`. Opens the session on the relay (§15.8), shows the code, starts a 5-minute limit | |
| 3 | N | Reads the code and stops the scanner. Shows the relay (§15.3) and starts its own 5-minute limit | The §15.3 rules. N has not used this `session_id` before. The user accepts the relay. N is not signed in. A device that has to sign in again, for example after a password change elsewhere, signs out first. Signing out keeps its device id and its anchor |
| 4 | N → T | **M1**: first handshake message, empty payload | T: the handshake authenticates. Whoever made M1 had the code. Someone else may have passed it on |
| 5 | T → N | **M2**: second handshake message. Payload `c_T = SHA-256(LP("yapstack.pair.commit.v1", r_T))` | N: the handshake authenticates. Whoever made M2 has the private key that belongs to the code, and read this M1. It does not say whose device or account that is |
| 6 | N → T | N uses its `client_id` and device key, or makes and stages new ones (below), so a later attempt uses the same ones. **M3**: `LP(0x03, r_N(32), client_id, ed25519_pub, label, platform, device_sig)`. N makes `label` from its device name as described under "The device's name" below | T: lengths, `device_sig` valid (below, strict verification as in RFC 8032), and `client_id` not already in the roster with another key |
| 7 | T → N | **M4**: `LP(0x04, r_T)` | N: `SHA-256(LP("yapstack.pair.commit.v1", r_T))` equals `c_T` |
| 8 | N | Shows the digits (§15.6) | Nothing is shown before step 7 passes |
| 9 | T | Asks for "the number on the new device". If that device shows an error or no number, the user should cancel | The typed number equals T's own. One try |
| 10 | T | Shows the device's name and makes the **identity check**, whose prompt names that device. Then fetches and verifies the current roster as in §7.5, adds N with the key from **M3**, signs `counter + 1` and uploads it with the enrolment (§15.8). If N is already listed with the same key, its entry is kept and not repeated, but its name is set to the one from **M3** | The verified roster T builds on lists T's own id **with T's own key**, is for this account at T's epoch, and is not older than or different from the one T saved at the same counter. One exception for the tenant: the first list of an account is signed before the relay assigns the tenant, so it names the nil tenant. T builds on it only if it is the list T saved itself at signup: counter 0, epoch 0, T alone with T's own key. The new list, the grant and N's checks always name the real tenant. On a retry, if N was on the list T built on first and is now missing or has another key, T stops: someone removed it meanwhile. T checks this right before signing, and again on a retry. The relay accepted the upload. If the list changed meanwhile, T verifies the new one and retries once. If the reply is lost, T reads the list again: if it carries exactly T's signature, the upload worked; if not, T may retry once. After a lost reply, T also reads the list again if the retry isn't accepted, because the first upload can arrive late. A list T signed and sent in this pairing, with the same signature over the same signed bytes, means that upload worked, and the grant names that list. Unless its counter is lower than that of a list T has verified since: then the relay is serving an old one, and T sends no grant. If N belongs to another account, T sends the refusal below in place of M5. T sends no grant unless N's entry, read from the accepted list, has the id and key from M3 |
| 11 | T → N | T first saves the number with that device in its own list. **M5**: the grant (§15.7). T then shows "**[name]** was added with the number **1735**" | N: shape and version |
| 12 | N | Signs in with its device key (§15.8) and checks the relay against the grant. Then stages the new session, **not confirmed** (below) | The §15.7 checks |
| 13 | N → T | **M6**: `LP(0x06)`, sent before any question to the user | Without M6, T adds that setup did not finish on the other device, and offers to pair again or remove it |
| 14 | N | Asks "Open YapStack on your other computer. Does its device list show **[this device's name]** with the number **1735**?" It names the relay and the email, and says how many notes are on this device and will be uploaded | Sync cannot be turned on until the answer is yes (below) |

```
device_sig = Ed25519.sign(N_device_sk, LP("yapstack.pair.device.v1", h, client_id(16),
                                          ed25519_pub(32), label, platform))
```

`h` is the Noise handshake hash, so the signature is useless in any other session.

**The device's name.** Both screens MUST show the same name, because the user sees both in
step 14. N removes control and direction characters from its device name (U+061C, U+200E,
U+200F, U+2028 to U+202E, U+2066 to U+2069), then shortens it to 64 bytes at a character
boundary. That is `label`. The name to show is made from `label` in the same way on both
sides: the same characters are removed again, because T can't rely on N to have done it, and
if nothing visible is left the name is "Unnamed device". White space and the characters
Unicode marks as ignorable count as not visible. N shows this name and not its own setting,
and T puts it in the roster.

A name can still imitate another device or be padded with spaces. The app MUST therefore show
it visually apart from the sentence around it, for example on its own line, and isolate its
text direction, so that a name can't look like part of our text or change how it reads.

**What a message may contain.** Every field has the exact length given here, and a message
with a missing, extra or longer field is refused. The lengths that vary:

| Field | Limit |
|---|---|
| Whole encrypted message | M1 is exactly 48 bytes and M2 exactly 80. The limits below keep the others far under the mailbox limit of 4 KiB (§15.8) |
| `label` | 0 to 64 bytes of UTF-8 |
| `platform` | 1 to 32 printable ASCII characters |
| `email` | 1 to 254 bytes, in lower case as defined in §15.7, no control or direction characters (the list under "The device's name") |
| Refusal `reason` | Only `0x01`. Any other value is refused |

In step 9 anything that is not exactly four digits is not a try, and T asks again. Four wrong
digits are the one try.

**The question in step 14** has three answers:

| Answer | Result |
|---|---|
| **Yes, start sync** | N first renews its sign-in at the relay, whether or not the access token has run out, and then asks whether the account's key changed since the pairing (below). It goes on only if both work. Then the staged session becomes the real one (below), and sync starts |
| **Not now**, or the window is closed | Nothing changes. Sync stays off and the question, with the same number, comes back when the app is opened. T keeps the number with the device in its list, so the answer can still be checked later. This is also the answer for someone who does not want to upload the notes yet. After 30 days the sign-in has run out, and N drops what it staged and asks for a new code. If the account's password changed meanwhile, or N was removed, N's sign-in is refused when it answers yes, and N shows the ordinary "Sign in again" state |
| **No, it doesn't** | N drops everything this pairing created and tells the user to make a new code (below) |

The number is what makes the question safe. T shows it in its own labelled place beside the
device, and only for a device that T paired itself. The digits come out of this pairing, and
N's own random value went into them after T was committed, so no other pairing gives the same
number except by chance (1 in 10,000). A name alone is not enough: an earlier attempt can have
left the same name there. And a name is text that another device or the relay chose, so it can
contain words and a number of its own. That is why the question says where to look, and why
names of waiting devices, which come from the relay, get the same cleaning and the same visual
separation as a paired device's name (above). If the number is not in that place, the answer
is No. Once M6 has
arrived the pairing is complete for T, whatever the answer is.

**What N stages.** Until the user says yes, the new session, its vault key, its account anchor,
the number, the device name, and an id and key that N had to make for this pairing are one
sealed record, apart from the app's normal session, identity and anchors. Nothing reads it but
the code that asks the question. Start-up, sync and an older version of the app see a device
that is signed out, exactly as before.

- **The record also holds the starting point:** the device id N had when the pairing began,
  or that it had none, and that it was signed out. On Yes and at every start, N continues only if its
  current device id is the starting or the staged one and no other session is signed in. If
  anything else is there, for example after "Not now" the user signed in with the password,
  N drops the record and ends its sign-in at the relay as for "No".
- **An id and key made for pairing** are saved before M3, apart from the identity and from
  any session, so that an attempt that stops after T's upload and a retry use the same ones
  and T's entry is reused. Yes copies them into the identity; No drops them, so the next
  attempt makes new ones.
- **One record at a time.** While a record is staged, N doesn't read another code: the user
  answers the question first, and "No" is the way to drop it. A new record never replaces one
  that is there.
- **The anchor is checked twice:** when N stages, and again on Yes, under the same lock as
  every other write of the session and anchors, **before** N copies the identity or moves the
  anchor, so that it compares with the anchor as it was and not with its own write. The tenant
  and salt must equal those of a saved anchor for this address and email, if there is one,
  the vault key must be its key, or one whose keyring proves the change (§16.2), and the
  list must not be older than it or different from it at the same counter. When N stages, that is the
  keyring of the sign-in answer (§15.7). On Yes it is that one with the keys from `GET /account/keys`
  added. An
  older app can have moved the anchor forward in between, for example by signing in and out
  after "Not now". If a check fails, N drops the record and ends its sign-in. A saved anchor
  for another tenant also stops it, whether the person forgot it or not, if its key is the new key or
  one of the earlier ones (§16.2): N then says "The device list on your Relay belongs to another
  account. Nothing was saved.", as a sign-in does. This is checked first, because forgetting the account
  can't help. Otherwise a saved anchor for another tenant that isn't forgotten stops it with "This
  device knows another account at this address." It
  offers the same way out as the password sign-in after a relay was set up again: "The server
  was set up again" explains what it means, and "Forget this account on this device" marks
  the anchors forgotten (SYNC_SPEC §5.3, #333). Then the user pairs again. A forgotten anchor
  is checked under the same two rules as a sign-in (§7.4 exception). A list with a device
  that any anchor for this address and email saw removed, forgotten or not, is refused. A
  forgotten anchor counts for a first list and for the forgotten tenant. So the forgotten account
  itself can be paired again, also after its key changed, if the keyring proves the change. A forgotten
  anchor of another tenant stops a pairing only by its key, as above.
- **Yes** first renews the sign-in. If the relay refuses it (a password change, a removal),
  N drops the record and shows the ordinary "Sign in again" state. If the relay can't be
  reached, nothing changes: the question stays, with "Couldn't reach your sync server. Try
  again when you're online." If the renewal reached the relay but its reply was lost, the
  relay has already replaced the refresh token, so the next Yes presents a spent one. The
  relay answers it again (A12, §3.2) and N goes on. A relay without A12 refuses it, and N
  drops the record and shows "Sign in again" as above.
- **The first write saves the new tokens, and nothing else.** The record stays unconfirmed. Renewal
  replaces the refresh token, so this comes before N asks the relay anything more: if N stopped
  after renewing with only the old refresh token saved, the relay would answer that token only until
  its successor is renewed (A12), or refuse it and end the sign-in. If this write fails, N drops the
  record and ends the sign-in. The 30 days start again here.
- **Then N asks whether the account's key changed** after the pairing. It fetches
  `GET /account/keys` and makes the checks of §16.5 with the staged key, the staged list and the
  devices its anchors saw removed. It always asks, because the answer also brings the keys from
  before the pairing. If the key is the same, the list MUST still pass check 3 of §16.5, except that
  it may be the staged list itself.

  | The relay's answer | What N does |
  |---|---|
  | Passes every check | Goes on with the key, the earlier keys and the list from the answer |
  | None, or one that says nothing, such as a server error | Stops. The question stays, as when the relay can't be reached for the renewal |
  | The new sign-in is refused, or the relay says that N isn't an active device | Drops the record, ends the sign-in and shows "Sign in again", as when the renewal is refused. Removing a device ends its sign-ins too |
  | Fails a check, or the relay is on an earlier key than the staged one | Drops the record, ends the sign-in and asks for a new code |
  | The relay definitely has no such route | At epoch 0, goes on with the staged key and list: such a relay can't change keys. Above 0, as a failed check |

- **Yes answers what was shown.** The relay's address, the email and the number stay those of the
  record. If the list from the answer names this device differently from the question, that is a
  failed check: no app can rename a listed device, except by pairing it again. For every device on
  that list that isn't on the staged one, N shows "was added" (§15.9), because the user answered
  without knowing of it. A device on the staged list that isn't on that one counts as removed (§7.4),
  also if N had no anchor.
- **If the record is another one by now,** whatever the relay answered, N leaves that one alone.
- **The second write saves the key, the earlier keys and the list, and marks the record confirmed,**
  all at once. That is the point of no return. N makes it under the lock, and only if the record
  still has the tokens of the first write and the starting point still holds. Otherwise it ends the
  sign-in, and drops the record unless that is another one by now. If its storage can't be read, the
  question stays. Then, under the same lock, it checks the anchor (above) with the earlier keys it
  has just saved, without asking the relay again, copies the identity and moves the anchor forward.
  **Publishing the session is the last step,** in the same locked step as deleting the record.
- **What a stop leaves:**

  | N stops | What is there afterwards |
  |---|---|
  | Before the first write | The record with the old refresh token. The question comes back, and the next Yes presents that token again (A12, above) |
  | Between the writes, or the second one fails | The record with the new tokens. The question comes back with the same number. Yes renews and asks again. "Not now", "No" and the 30 days work as before, and "No" ends the sign-in with the new tokens |
  | After the second write | A confirmed record, handled at start as below |

- **Dropping the record deletes only what this pairing staged.** Saved anchors, earlier keys and the
  library stay.
- **A key change before N signs in** (step 12) is not followed. The served list then isn't the one in
  the grant (§15.7), so nothing is staged and the user makes a new code.
- **At start, a confirmed record** is handled by what is signed in:
  - The live session is the staged one, the same sign-in: the app stopped after publishing
    and before deleting the record. N only deletes the record. It does not end the sign-in.
    "The same" means the same address, email, tenant and device id. The tokens can't be
    compared, because sync may have renewed them after publishing.
  - No session: N can't tell a stop before publishing from a session that was published and
    then signed out with an older app, so it treats both as signed out. It drops the record,
    ends the sign-in, and the user pairs again. A sign-in therefore never comes back after an
    explicit sign-out.
  - Another session: as above, the record is dropped and its sign-in ended.
- **No** ends the sign-in at the relay if it can be reached (§15.8), then deletes the record. If
  the app stops before the deletion, the question comes back.
- **Every stop after `pair/finish` in which N received tokens** ends that sign-in at the
  relay, including a grant check that fails and a list that moved.

**What "No" leaves behind.** On N: nothing from this pairing. An id and key that N already had
stay, because they can belong to the user's real account. At the relay and on T: N stays in
that account's device list until someone removes it there. If the relay could not be reached,
N's sign-in also stays valid there for 30 days after it was last renewed, but N has deleted
it, so it can only be used by someone who copied it, and they can keep it alive by renewing
it. Ending a sign-in does not stop an access token already issued from working until it runs
out, at most 15 minutes. If the reply to `pair/finish` is lost, N has no token to end: the
sign-in exists at the relay, nobody honest holds it, and it runs out after 30 days. The account's owner keeps nothing of N's but its name, id and
public key.

A stranger's values never replace anything N had saved, because they are only ever in the
staged record.

**A device id that belongs to another account.** A device id is unique across a whole relay.
This happens without an attacker when someone first signed up with another email by mistake.
The relay refuses the upload with `device_other_account`, and T sends `LP(0x07, reason(1) =
0x01)` through the channel in place of M5. N then offers **Start again as a new device**, which
replaces its device id and key and asks for a new code. The old id stays in the other
account's device list, and the app says so. The pairing uses a new id and key from the next code
on, and they replace the device's own only at yes; "No", or any drop of the staged pairing,
leaves the device's own id as it was. When the refused id was one made for this pairing (N had
no id of its own), N replaces it at once and just asks for a new code.

**If either side stops part-way:**

| Stopped | State | What the user does |
|---|---|---|
| Before step 10, or the identity check is cancelled | Nothing changed. N has only its own device key | Make a new code |
| T's upload was refused because N belongs to another account | Nothing changed on T's account | Choose "Start again as a new device" on N, then make a new code |
| After the upload, before N has the grant | N is on the list without a key or a sign-in. It cannot read anything | Make a new code. The entry is reused |
| After the grant, before step 12 is staged | Same, but N's sign-in may have been used up and may be open at the relay. The grant was only in memory | Same |
| Another device changes the list between T's upload and N's sign-in, for example when two computers are paired at the same moment | N stops, because the relay no longer serves the list from the grant, and ends its new sign-in at the relay as "No" does. Of two computers paired at the same moment, the first one needs a new code | Make a new code |
| After step 12, before M6 arrives | N has staged its session. T shows the name and the number, and that setup did not finish | Answer the question. T shows the number |
| At the question, or while answering | Staged, or marked as confirmed | Answer it later. A confirmed record is dropped at the next start, its sign-in ended, and the user pairs again, unless the session was already published, which only deletes the record |

Rules for the whole session:

- **One attempt.** T performs one handshake per code, and N uses each code once. N remembers
  the session ids it has used for an hour, across restarts, and refuses them. After any
  failure N stops scanning and says to make a new code on the other computer. This limits an
  attacker who shows N a replaced code while T waits in one session: every reading would be
  another guess. An attacker who keeps changing their own code gets past the memory, so four
  digits are what keeps that small (§15.6). A wrong digit, a message that does not
  authenticate, an out-of-order message or the time limit ends the session. Neither side
  retries, and a new attempt needs a new code.
- **T decides when it is over, until the roster upload.** Before T starts uploading the new
  roster, closing the window, locking the screen, sleep, quitting or the time limit makes T
  erase its keys. After that T accepts no message and sends none, whatever the relay says.
  Once the upload has started, closing, locking or sleep no longer stops it: if the relay
  accepts the roster, T still sends M5, or the refusal, and then erases its keys without
  waiting for M6. A device on the signed roster is never left without the keys it needs.
  T cannot call back an M5 that is already sent: the relay can deliver that later, and N
  accepts it until its own limit ends.
- **Each message is encrypted once and read once.** A lost reply is retried with the same
  encrypted bytes. M5 and the refusal use the same counter, so T sends one or the other.
- **The digits never leave the two screens.** T compares them locally and never tells N or
  the relay what was typed.
- **The vault key is sent only in M5**, after the digits matched and the relay accepted the
  roster.
- **N keeps the grant in memory** and saves nothing but its own device key until step 12
  passes. If sign-in fails it erases the grant.

The relay cannot make T show a prompt. T listens only while the user has the window open.

### 15.5 The channel

**`Noise_NKpsk0_25519_ChaChaPoly_SHA256`** (Noise Protocol Framework, revision 34), from a
maintained library. N is the initiator and T the responder.

```
static key of T  = t_pub            (made for this session, never T's device key)
psk              = code_secret
prologue         = LP("yapstack.pair.prologue.v1", code_version, relay_url, session_id)
```

- **Why NK.** N knows T's key before it starts, because it read it from T's screen. N has
  nothing T could know in advance, so the handshake leaves N unauthenticated. The Noise
  specification gives messages from N source level 0 ("may have been sent by any party").
  The digits close that gap, so T sends nothing secret before they match.
- **Why psk0.** M1 already needs the one-time secret, so a party without the code fails at
  the first message (PC1).
- **The prologue** ties the channel to the relay address and the session. An
  edited code makes the handshake fail (PC2).
- **This does not change §1.1.** Content and stored keys still use XChaCha20-Poly1305 with
  random nonces. The channel uses ChaCha20-Poly1305 with Noise's counters, which is safe
  here because two parties use fresh keys for at most four messages. Nothing sealed by the
  channel is stored as content.

**Libraries compared** (registry, repositories and advisories read on 2026-12-13):

| Library | Maintained | Independent audit | Licence | Verdict |
|---|---|---|---|---|
| [`snow`](https://github.com/mcginty/snow) 0.10.3 (Noise) | Yes, released 2026-12-01 | Trail of Bits, January 2024, with a fix review in March: 1 medium, 1 low, 8 informational; 8 resolved. [Report linked from its README](https://github.com/mcginty/snow#security). It covers an earlier commit, not 0.10 | Apache-2.0 or MIT | **Recommended** |
| [`hpke`](https://github.com/rozbb/rust-hpke) 0.15.3 (RFC 9180) | Yes, released 2026-12-13 | No paid audit, by its own README. Cloudflare reviewed version 0.8 | MIT or Apache-2.0 | Good library, wrong shape. HPKE seals in one direction, so we would have to design the two-way handshake and its transcript |
| [`clatter`](https://github.com/jmlepisto/clatter) 2.3.0 (Noise, post-quantum) | Yes, released 2026-08-30 | None, by its own README | MIT | Revisit if it is audited |
| [`noise-protocol`](https://github.com/sopium/noise-rust) 0.2.1 | Slow: 0.2.0 in 2023, 0.2.1 in March 2026 | None found | Unlicense | No advantage over `snow` |
| [`crypto_box`](https://github.com/RustCrypto/nacl-compat) 0.9.1 | Last stable release 2023 | Cure53, version 0.7.1 | Apache-2.0 or MIT | Encrypts single messages. We would have to design the handshake |
| [`spake2`](https://github.com/RustCrypto/PAKEs) 0.4.0 | Last stable release 2023 | None: "never received an independent third party audit" | MIT or Apache-2.0 | Suits a short typed code. Ours carries 256 bits, so it is not needed |

All of these licences can be used in an AGPL-3.0 project.

Conditions on `snow`:

- **0.10.3 or later.** On 2026-12-01 the project published GHSA-hxgq-9wwm-g797 (medium, nonce
  reuse when a failed write is retried), GHSA-5396-6p4r-5hxg and GHSA-wgf2-rcv2-vhhr (both
  low). 0.9.7 carries the fix for the first only. Three advisories in one day is also a sign
  that more people are looking, so dependency alerts for it must be acted on.
- **Never retry on the same handshake state.** Any error drops it. The one-attempt rule
  already requires this, and it avoids the first advisory's failure even if it comes back.
- **Pass keys as fixed-size arrays,** which rules out the second advisory's wrong lengths.
- **It does not reject low-order X25519 keys,** which make a Diffie-Hellman result that
  everyone can compute. Its X25519 step is replaceable through its public `CryptoResolver`
  interface, so our code wraps it and fails when the result is all zeros, as RFC 7748 §6.1
  allows. Only someone who already has the code could get that far, so this is a precaution.
- **It does not erase its keys from memory.** The audit lists this as unresolved
  (TOB-SNOW-8), and the 0.10.3 source still has no zeroing. See §15.12.
- **Only the features this suite needs:** `use-curve25519`, `use-chacha20poly1305`, `use-sha2`
  and `use-getrandom`. Its `std` feature is left out, because it adds elliptic-curve and
  hash packages to the lock file that are never compiled.
- It adds nine packages, all MIT, Apache-2.0 or BSD-3-Clause. They include second copies of
  `curve25519-dalek` (5.x) and `chacha20poly1305` (0.11) next to the versions already used.
  That is a cost in size and review, not a conflict.

**What we still compose ourselves.** Noise does not include the digits. §15.6 is a published
method built from SHA-256 and HKDF, with no new primitive, but putting it together is our
work. It is the first thing an independent reviewer should check.

### 15.6 The digits

```
c_T     = SHA-256(LP("yapstack.pair.commit.v1", r_T))            # sent in M2
okm(8)  = HKDF-SHA256(salt = h, ikm = LP(r_T, r_N), info = "yapstack.pair.digits.v1", L = 8)
digits  = u64be(okm) mod 10000      # always shown as four digits, "0042" included
```

This is a short authentication string with a commitment, the method of Vaudenay (CRYPTO
2005) and of ZRTP (RFC 6189 §4.4.1.1). T fixes `r_T` before it sees `r_N`, and N releases
`r_N` only after it holds T's commitment. Someone between the devices must fix their own
values before the last honest random value appears, so they get one blind guess. The modulo
bias is below 2⁻⁵⁰. This is an argument and a simulation, not a formal proof.

**What the digits protect against.** Each needs an attacker who has seen or replaced the code.

| Situation | Chance for the attacker |
|---|---|
| The relay alone, without the code | None. It fails at M1 and never reaches the digits |
| Someone copied the code and connected first | Their device shows them the right digits for **their own** channel. The user's device shows an error and no number. The attacker wins if the user types a number from them, or a random one that happens to match: 1 in 10,000 |
| Someone **replaced** the code and relays between both devices | 1 in 10,000 for each pair of numbers the attacker can choose to bring together |

The number of pairs is what counts. With one T session and one N that reads k codes, the
chance is about k in 10,000: 0.03% for 3, 0.10% for 10 and 0.60% for 60. If several T sessions
and several readings on N are open **at the same time**, an attacker can match any of one with
any of the other. Five of each is 25 pairs, or 0.25%. The design keeps this small: a T has one
session, an N has one, each ends after 5 minutes, and every one needs the user.

**What they do not protect against.**

- A user who is persuaded to type a number an attacker tells them.
- The user's new device joining an attacker's account. Step 14 is the check for that.
- Malware on either device, or an attacker at an unlocked T who passes the identity check.
- They are not a password. Anyone may learn them once the session is over.

The user **types** the digits because a yes or no question is easy to approve without looking.

### 15.7 What is handed over, and N's trust anchor

```
grant = LP(0x05, grant_version(1) = 0x01, tenant_id(16), email, vault_key(32),
           vault_key_epoch(u32be), salt_enc(16), roster_signature(64))
```

`roster_signature` is the Ed25519 signature (§7.2) on the roster T uploaded in step 10, which
already lists N. It names exactly one list: a list that differs in any byte has another
signature. Nothing else is handed over: no password, `auth_key`, `master_key`, recovery code,
token, or device key of T. N keeps its own device key and its own tokens.

N treats the grant as its **account anchor**. Before staging anything it checks the relay's
sign-in answer against it, and stops if any of these is false:

- `tenant_id` and `salt_enc` are equal to the grant, and so is the account email after both
  are put in lower case. The grant carries the email in lower case. Lower case means Unicode
  lower case, as Rust's `str::to_lowercase` gives it, everywhere in pairing. It is the rule
  the relay and the A10 proof already use.
- The served roster carries **exactly** `roster_signature`, and that signature verifies over
  the served list with the key derived from `vault_key`. An older list, a newer one and another
  list at the same counter are all refused, and the pairing starts again with a new code. A
  newer list is normal if another device changed it in those seconds. Accepting one would let
  a relay lead N to a separate history.
- The list names the grant's tenant and epoch, and N's `client_id` with N's own public key.
- Above epoch 0, the answer has a `wrapped_keyring`, and it opens under the grant's vault key for the
  grant's tenant and epoch (§16.3). This holds for an N without an anchor too, because Yes would stop
  there anyway. N then says what a sign-in says: "Your account's earlier keys on the Relay can't be
  opened. Nothing was changed. Ask whoever runs the Relay." A new code wouldn't help. N stages the
  earlier keys with the session.
- If N has a saved anchor for this address and email, its tenant and salt are the grant's,
  the anchor's key, if it names one, is the grant's or is in that keyring (§16.2), the list is not
  older than it, and
  at the same counter it is the same list. This is
  checked again before the session is published (§15.4).

This closes, for paired devices, the two places where a first sign-in has to trust the relay:
the stale roster (§7.4 C2) and the substituted salt (§2.1, §3.3).

**What can't be detected.** T can only pass on what T knows. If a dishonest relay has shown T
and another device two different histories, both validly signed, N joins T's. Neither T nor N
can tell, because they never compare lists with the other device directly, and nothing in this
section does. A relay that hides a newer roster from T is the same case.

### 15.8 Relay changes

Pairing needs a relay update. All changes are additive.

| Change | Rules |
|---|---|
| `GET /sync/info` adds `pairing: 1` and `decline: 1` | A missing field means that feature is not supported. They are separate because Decline ships first |
| `POST /pair/session` | Active device with a sign-in that has not been ended, per-(tenant, IP) limit. The relay must know **which sign-in** calls, not only which device: access tokens carry `sid`, the id of the sign-in (refresh-token family) they were issued with (#329). The route uses `require_live_sign_in` under the locks below, and stores that sign-in as the permission's **owner**. Ending that sign-in, by sign-out, reuse detection or a password change, deletes the open permission in the same transaction. An access token without `sid`, issued before #329, is refused there with 401, and the app renews it and tries once more. Takes the `session_id` and stores the **enrolment permission** described below. A `session_id` that exists already is refused, never overwritten. A new session replaces the device's own open one |
| `POST /pair/password` | The device that opened the session, under the sign-in rate limit. Returns the password-wrapped vault key for a correct `auth_key`. A wrong `auth_key` gets 403 `wrong_password`, and only once the token is valid; a refused token gets the usual 401, so T renews once and sends again. Used only when T asks for the account password (below) |
| `PUT /pair/message`, `GET /pair/message` | One write per slot, at most 4 KiB. Both devices stop reading a reply at 4 KiB and check a message's length before they allocate for it (`MAX_MESSAGE_BYTES`). Writing the same bytes again succeeds, so a lost reply can be retried. Different bytes are refused. N needs only the session id, with per-IP limits. Writing T's slots needs the token of the device that opened the session. Reads wait up to 25 s |
| `DELETE /pair/session` | T cancels. Deletes an open permission, not one that was already used for an upload |
| `PUT /devices/roster` adds `paired_device`, `pair_session`, `pair_handshake` and `enrol_proof` | Active callers only, never on the A7 recovery path, never together with a removal. Needs the caller's open permission. `paired_device` is the only device this upload may make active: every other id in `active_devices` must be active already. The relay does not trust detached fields: it computes the list's canonical bytes (§7.2) from the submitted list, checks their SHA-256 against `enrol_proof`, and takes the counter, epoch and active members from that list. A detached `counter`, `vault_key_epoch` or `active_devices` that disagrees is refused before anything is written. A device removed after the permission was opened can't be made active by it (`pair_device_removed`), checked under the device's lock. A pairing started after the removal can add it again. The row, the roster and the permission change in one transaction. Refusals carry different reasons: `device_other_account`, `device_key_mismatch`, `pair_session_ended`, and the existing 409 for "the list changed". T retries only the last one, and tells the user when a device belongs to another account |
| `POST /auth/pair/finish` | Signs N in with its device key (below). The body is `{email, session_id, client_id, proof}`, with the email from the grant. The relay finds the account from the email with `yapstack_lookup_login`, as the password sign-in does, because row-level security hides the permission until the account is known, and the account must not be taken from the request. The device must be **active**. Per-IP limit. Every failure is the same 401 |
| `POST /auth/sign-out` | Takes the refresh token. Ends that sign-in and the same device's older ones, never a newer one. `/sync/info` has `sign_out: 1` when the relay has it. Without it, signing out leaves a refresh token valid for up to 30 days. It is useful without pairing and is its own pull request (#329). "No" in step 14 uses it |
| `POST /devices/decline` | Active devices only, per-(tenant, IP) limit. Body: the waiting `client_id` and the id of its request. See "Declining a join request" in §15.10 |
| Reads need an active device (PD2) | Pull, completeness, stream, snapshot and audio refuse `pending`, `revoked` and device-less tokens. An open stream ends when its device stops being active. `GET /devices` and `GET /devices/roster` stay open, because a waiting device needs them |

The mailbox lives in memory, like the rate limiter. It is never written to the database, so
pairing messages do not reach backups. A session is dropped after 5 minutes, or a minute
after M6. A relay restart ends it. The session id travels in a header and not in the path, so
proxy access logs do not collect it.

**The enrolment permission.** One database row for each session, with `session_id` as its
key, which also makes it the id of the enrolment:

| State | Set by | Ends |
|---|---|---|
| **Open**, for T | `POST /pair/session` | Used by the roster upload, T cancels or signs out, a new session from T, or 10 minutes after it was made |
| **Enrolled**, for N | The roster upload that added N, in the same transaction. It stores `pair_handshake`, which T's `enrol_proof` covers | Used by `pair/finish`, or 10 minutes after the upload |

An expired row never counts. Whenever a row is made or used in an account, the relay deletes
that account's expired rows in the same transaction. It also sweeps at start and every hour,
through a small security-definer function that deletes only rows more than 10 minutes old.
Removing T or N deletes the row. A password change deletes every row of the account in the
same transaction that ends the sign-ins. Recovery, which ends no sign-ins, deletes them too,
and takes the user row `FOR UPDATE` for it instead of `FOR SHARE`. So an upload that was sent before a
password change and arrives after it is refused, also when T itself made the change. A device
whose sign-in was ended can't open a new session either, although its access token still works
for up to 15 minutes for what a token alone allows.

**A relay restored from a backup.** Open sessions live in memory, so a restart ends them. A
permission row in the backup is only usable within 10 minutes of when it was made, by the
clock. A backup taken between an upload and `pair/finish` and restored within those 10
minutes can therefore accept that same sign-in proof once more. Only someone who holds that
exchange's proof can use it, which is N, or someone who copied N's request over `http`. After
10 minutes the row is dead.

**When T asks for the account password,** it sends `auth_key` after the digits match. T accepts
the password only if the returned wrap opens to the vault key T already holds. Otherwise a
dishonest relay could wave through any password typed by someone at an unlocked T. One limit
stays: a dishonest relay that kept an **old** wrap can return it, and then the old password it
was made with passes the check. A password change does not change the vault key, so T can't tell.

```
enrol_proof  = Ed25519.sign(T_device_sk, LP("yapstack.pair.enrol.v1", session_id(16),
                   handshake_hash(32), tenant_id(16), approver_client_id(16), client_id(16),
                   ed25519_pub(32), roster_digest(32), roster_signature(64)))
signin_proof = Ed25519.sign(N_device_sk, LP("yapstack.pair.signin.v1", session_id(16),
                   handshake_hash(32), tenant_id(16), client_id(16)))
```

`handshake_hash` is the Noise handshake hash `h` of this exchange (§15.5). `roster_digest` is
SHA-256 of the canonical bytes (§7.2) of the list in the same upload.


- **`enrol_proof`** is checked against T's stored key, and its `roster_signature` against the
  one in the upload. Without it, a stolen 15-minute access token would be enough to enrol a
  device that keeps relay access for good. With the list's signature in it, the proof can't be
  put beside another list. The signature covers the list's counter, so the proof needs no
  counter of its own. The relay checks that the signature in the proof is the one in the upload,
  and that the digest is the one it computes from the uploaded list (above).
- **`signin_proof`** is checked against N's **stored** key and the `pair_handshake` the
  enrolled permission holds. The relay takes the enrolled
  permission for that `session_id`, checks that it names this device and tenant, requires the
  device to be `active`, deletes the permission and returns tokens bound to `client_id`, the
  tenant id, the account email, `salt_enc` and the signed roster. It does not return a wrapped
  vault key.
- **`signin_proof` needs no nonce and no list.** It names this exchange by its handshake hash,
  and one permission comes from it, so a proof for one enrolment can't use another, even if a
  session id were ever used twice. A stranger's relay can't pass the proof on to the
  real one either, because N refuses a session id it has used, and the real relay has no
  enrolled permission for the stranger's.
- **Lock order:** user, capability floor, roster, devices, enrolment permissions, token
  families. In every commit order, the tests check the permission, the token family, the
  device's status and what an issued access token can still do, each on its own. `POST /pair/session`, an upload with `paired_device` and `pair/finish` all lock
  the user row first, and check the caller's sign-in, the permission and the device's status
  only after that. Every roster upload, a removal too, takes the user row `FOR SHARE` first.
  `pair/session` and `pair/finish` lock the device row before the permission row, the order
  a removal and a sign-out use when they end a permission. So a password change or a sign-out either commits before the check, which
  then fails, or waits until the row is written and then deletes it. Password change and recovery get a small fix to follow
  the same order. Locking only the device row is not enough: a sign-in or an enrolment could
  then survive a password change that runs at the same moment.
- T never asks the relay for N's tokens. That would put N's credentials in T's hands and
  break the A10 rule that a token names the device that proved its key.

**What a dishonest relay can do**

| It can | Result |
|---|---|
| Drop, delay, reorder or repeat messages, or claim the session ended | Pairing fails or times out. Nothing is revealed. Identical bytes written twice count as one message and do not extend the session. An M5 that T sent can still be delivered after T closes, until N's own limit |
| Change or replace a message | The channel rejects it and the session ends |
| Connect as N itself | It has no code, so M1 fails |
| Put its own device in the device list | T takes N's key from the channel and membership from the signed roster, so it is never signed in |
| Say it accepted the roster when it did not | N holds the vault key, which the user approved, but refuses the old roster and reports it |
| Serve N another roster, salt, account or email than the grant names | N stops |
| Show T and another device different histories | Not detected (§15.7). N joins T's |
| Work with a removed, declined or waiting device that has the vault key | That device can sign lists and changes that other devices accept, because the list key comes from the vault key. Only key rotation (§4.4) ends this |
| Pretend it does not support pairing | The user is offered password sign-in, with today's weaknesses (§3.3). It is always the user's choice |
| See that a pairing happens, when, between which IP addresses, and message sizes | Accepted. It already sees sign-ins |

### 15.9 Threats and results

| Threat | Result | What is left |
|---|---|---|
| **Malicious relay** | Cannot read the grant, join, or change it (PC1, PC3, PC9) | It can block pairing |
| **Relay records everything now, breaks X25519 later** | Still needs `code_secret`, which it never saw (PC4) | Not covered if the recorder also saw the code, for example a chat provider that also runs the relay |
| **QR photographed or shown in a shared screen** | Expires in 5 minutes and works once. If the photographer connects first, the user's device shows an error instead of a number, and a wrong number ends it (PC5, PC6) | A user who types a number anyway: 1 in 10,000. A user who is talked into it |
| **Link leaked** through chat or clipboard history | Same as a photograph. After use, cancel or expiry it is worthless (PC6, PC7) | Same |
| **Link or QR replaced** by someone else's | Two different attacks. **Standing between the devices:** the commitment leaves one blind guess per reading of a code against the number on the other screen (PC8). **Taking N into their own account:** this needs no guess and no digits. N joins, and is stopped only by the step 14 question, because the user's real T does not show the device with that number (PC15) | 1 in 10,000 per reading for the first. For the second, a user who answers yes without looking |
| **Wrong device approved** | T signs only the key that came through the channel whose digits matched. T then shows the name and offers Remove. Every other device shows a lasting notice (PC22) | The name is chosen by the new device, so T shows it only after the digits match. The other devices' notice has the limits below |
| **Replay** of old messages, enrolments or sign-ins | New keys and a new session id each time, the list's signature inside `enrol_proof`, and a permission that works once (PC10, PC11) | None known |
| **Two new devices race for one code** | The first takes the slot. The other says the code was already used. T talks to one device only (PC5) | The user makes a new code |
| **Two trusted devices pair at once**, or pairing meets a removal | The roster counter lets one win. The other verifies the new roster and retries once. A removed T is refused (PC12) | A second conflict means starting again |
| **Password changed while a pairing is running** | The change deletes the permission, so an upload or a sign-in that arrives later is refused (PC11) | An access token that was already issued reads and writes for up to 15 minutes, as after any password change |
| **A removed device that kept the vault key, with the relay's help** | Not defended, by pairing or by anything today. Together they can sign a list that other devices accept | Until key rotation (§4.4) |
| **`http` relay** | The channel still hides the grant and the digits | Someone watching the connection gets the sign-ins (§15.3) |
| **Guessing the digits** | One try per session (PC6) | The table in §15.6 |
| **T stolen while unlocked** | The identity check comes after the digits, for that one device, so a window left open is no help (PC14) | The thief can read what is on T. Someone who can pass the identity check can add a device |
| **T's access token stolen**, without its keys | Cannot sign a roster or an `enrol_proof` (PC11) | Ciphertext for up to 15 minutes, as today |
| **Stranger's code opened on the user's new device** | Same as the second case of a replaced link. The relay's address and the step 14 question, with its number, are the checks. The email proves nothing, because sign-up does not verify it and a stranger's relay can show any address (PC15) | A user who accepts all of that. **This is social, not cryptographic** |
| **Malware on T or N** | Not defended. The identity check runs in our app, so a program running as the same user can go around it: it can read the stored session and take the vault key. On Windows this is easiest, because any program running as the user can read the key that seals the session (`session-key-v1`) from Credential Manager. On a Mac the system asks before another app reads it | Unchanged from today. The check stops a person at the keyboard, not a program |

**The notice on other devices.** Today a waiting device raises a lasting alert everywhere,
because it is `pending`. A paired device is never `pending`, so that alert would not appear.
Every other device of the account MUST therefore show "[name] was added to your account" when
its verified roster lists a device that its last verified roster did not. For this each
device reads and verifies the signed roster when sync starts and at least every 15 minutes
while the app runs with sync on, and stores the members it saw. With nothing stored yet, as
on the first read after an app update and on N's own first read, it stores the list and shows
nothing. A device shows no notice for one it added itself. The notice stays
until the user dismisses it, offers Review, and does not depend on the relay's device list.

The notice reports a difference between two lists the device has seen, and no more. A device
that was added and removed between two reads is not reported. A relay can hold a new list
back for as long as it likes, and someone with the vault key can sign a list in which an
addition looks like an old member.

### 15.10 Declining, removing, the recovery code and a forgotten password

**Declining a join request.** A device that signed in with the password waits for approval.
Today the request can only be ignored, and it stays on every screen. The pairing work adds
Decline. It is not needed inside pairing, where cancelling on T does the same.

- **Who may decline:** any active device of the account. It needs no password or identity
  check, because it gives nobody access and the other device can ask again. A waiting or
  removed device cannot decline, and an active device cannot be declined. It has to be
  removed, which asks for the password. The app does not offer Decline for a waiting device
  that its verified signed roster already lists, which can happen after a relay is restored
  from a backup.
- **Which request:** each time a device asks, its request gets a new id, and Decline names the
  one the person saw. Signing in again while still waiting keeps the same id, so the password
  can't be used to step around a Decline. Otherwise a Decline that arrives late could end a newer request from the
  same device. Approval has no such id, because it admits the same device with the same key
  that the person compared. That has a consequence the person should know: an approval that
  was prepared before a Decline can still admit the same device's next request, because it is
  consent to that key and not to one request.
- **What the relay does:** in one transaction, under the same roster lock as an approval, it
  changes a `pending` row to `revoked`, sets a new `declined_at`, clears any one-time sign-in,
  and ends the device's sign-ins. It also ends the 15 minutes after a recovery in which a new
  password can be set without the old one. The signed roster does not change, because a
  waiting device was never in it.
- **`declined_at` exists only on a `revoked` row.** A database constraint enforces this, and a
  trigger clears it in any statement that moves the row out of `revoked`: asking again,
  recovery or pairing. Otherwise one device that was declined and later paired would make the
  relay refuse every later approval.
- **What the relay answers:**

  | The device is | Answer |
  |---|---|
  | Waiting | Declined |
  | Waiting with a newer request than the one named, or declined with an older one named | 409 `request_changed`. The app reads the list again |
  | Already declined | Success, and nothing changes |
  | Active | 409 `already_approved` |
  | Waiting, with a recovery grant that has not expired | 409 with its own code |
  | Removed, unknown or in another account | 404 |

- **Decline against approve:** the first one to commit wins. An ordinary approval that names
  a row with `declined_at` is refused with 409 `device_declined`. Pairing may still add that
  device.
- **What the declined device sees:** "Your request was declined on another device", with Ask
  again and Sign out. Its own notes stay on it. In `GET /devices` its `status` stays
  `revoked` and a separate field, `declined: true`, says why. There must be no new `status`
  text, because older apps treat everything except `revoked` and `pending` as approved and
  would show a stranger as one of the user's devices. Once its access token has run out the
  refused refresh carries the code `device_declined`, so a device that was asleep is told
  too. N ignores a decline when the signed roster lists N with its own key, because then the
  relay's answer is wrong. Ask again is a new password sign-in. It makes a new waiting
  request.
- **What the person who declined sees:** the request disappears on every device, with "If
  this wasn't you, change your password." Whoever asked knew it.
- **Recovery is not blocked.** A declined device that uses the recovery code gets its grant
  (A7), and a removed one does not: it waits for approval. The relay decides this from why the
  row was revoked, `declined_at`, in the same transaction as the recovery. A device that holds
  an unexpired grant cannot be declined. Whoever has the
  recovery code can approve themselves anyway. Without these two rules, someone at an
  unlocked computer could keep declining and lock the owner out.
- **Older apps that could approve** already hide `revoked` rows, so the request disappears
  there too.
- **An older app that is waiting** (alpha.13, and alpha.14 without #321) is not told in its
  setup window. That window moves on as soon as the device is no longer listed as waiting, so
  after a decline it reaches "Turn on sync". Turning it on is refused, at first with "This
  device was removed from the account on another device" and later because its sign-in has
  ended. Nothing syncs. Settings shows the device as removed. #321 fixes the setup window, so
  **the first app that offers Decline MUST already contain #321.**

Decline is a rule the relay follows. It does not take back the vault key, which a password
sign-in already unlocked.

**Removing a paired device** works as today (SYNC_SPEC §5.7). The relay refuses it at once,
and with PD2 that includes reads. It cannot use its device key to return, because removal also
clears an unused one-time sign-in (PD7, PC11), and whoever holds it may not know the
password. That is better than today, where knowing the password is
enough to come back as a reader. These limits do not change:

- It keeps the notes it already has.
- It keeps the vault key. Until §4.4 rotation is built, the removed device together with the
  relay, or with a copy of the relay's database, can read notes written **after** the removal.
- It can also work with a dishonest relay to sign a device list or send changes that the other
  devices accept, for the same reason and as long.
- A download link for audio or a snapshot that the relay issued before the removal works until
  it expires, 15 minutes by default.
- Devices that a stolen T added before it was removed stay on the account. The Remove dialog
  MUST list the remaining devices and ask the user to check them. It must not filter by
  `added_at`, because the thief's T signed that date.

**A device that never had the password:**

| Event | What happens |
|---|---|
| Removing another device from it | Asks for the account password, as on any device. It has `salt_enc` from the grant, so this works |
| Password changed elsewhere | Signed out like every other device (A9), and an unused one-time sign-in is cleared. It comes back with the new password or by pairing again. Its notes and vault key stay |
| Offline for more than 30 days | Same |
| Password forgotten, recovery code available | Recovery works from any device (A7), then a new password can be set. Until then a T without biometrics cannot pair |
| Password forgotten, recovery code lost, one device still working | Notes stay readable. New devices can be paired **only from a device that can check a fingerprint or face**. A Windows PC, or a Mac without Touch ID, cannot add any device. **No device can be removed and the password cannot be changed.** When the last device is gone, the data is lost |

The last row exists today, but pairing makes it more likely. People who never type their
password will forget it, and a paired device never showed them the recovery code. An active
device that holds the vault key could safely make a new recovery code after the identity check,
but the relay has no rule that allows it. That needs its own amendment, and PD8 asks for it
before phones can be paired. Until then the Sync page SHOULD ask from time to time whether the user still
has the recovery code.

> **A13 and A14 (amendments, owner-ratified 2026-12-28, §16; A13 is partly built).** They change
> this section as follows:
>
> - **Removing a device** then rotates the vault key (§16.8). The second limit above ends: the
>   removed device can't read what is written with the new key. Of the third, signed lists end for
>   each device that has the new key, but changes sealed with the old key don't (§16.11). The
>   other limits stay.
> - **Password forgotten and recovery code lost, one device still working:** that device makes a
>   new recovery code after the identity check and uses it to set a new password (§16.7). A
>   device that can't check a fingerprint or face still can't.

### 15.11 Older apps and relays

| Case | Result |
|---|---|
| New T, old relay | "Update the relay to add devices this way." Password sign-in is offered as a separate choice, never started automatically |
| New app, relay without `decline` | Decline is not shown. The request can be ignored, as today |
| New relay, old apps | No change. They never see the new routes |
| Relay without A12 (§3.2) | A renewal whose reply was lost can't be asked for again, and the device signs in again, as before |
| App up to alpha.15, relay with A12 | A late retry returns an access token that has run out. If the app was running, it asks to sign in again, as with an older relay. If it was restarted, it carries on |
| Old device already on the account | Accepts the new roster, because the roster format (§7.3) does not change. It sees the paired device like any other |
| Old app as the new device | It cannot read the code. The user signs in with the password |
| N goes back to an older app with a staged pairing | The older app does not see it and runs as before. When the newer app returns, the rule above applies: it continues only if the device id and session are the starting or the staged ones, and otherwise drops the staged pairing and asks for a new code |
| Unknown `code_version` or `grant_version` | Refused with "update this app". Nothing is guessed |
| Old app waiting for approval on a new relay | Reads are refused until it is approved. Current apps do not sync while waiting, so nothing visible changes |
| Sign-in from before A10, without a device | Could read until now, and is refused after PD2 |
| Relay restored from an old backup | The paired device may be missing and the roster older than its anchor. It refuses the older roster, as every device does. Pair it again after another device has repaired the roster |

### 15.12 Logs, screens and memory

- **Never logged, on either device or the relay:** the code or any part of it, the session
  id, digits typed or shown, random values, keys, proofs, the grant, message bodies, the
  email, device names.
- **Logged:** the step reached and a fixed reason such as `expired`, `cancelled`,
  `wrong_digits`, `bad_message`, `code_already_used`, `other_account`, `relay_refused`. The
  relay counts outcomes without account or address.
- **Stored on purpose, and only there:** N's sealed staged record (§15.4), and on T the digits
  beside the device in its own list, sealed like the session. The digits protect nothing once the
  session is over. The relay stores the session id, in the permission, and each device's name,
  as today.
- Types that hold secrets have no `Debug` output. Analytics get no pairing events.
- On T the code text and typed digits pass through the webview, because it draws them. On N
  the pasted code does. The vault key, the random values and the channel stay in Rust. The
  one-try rule, the time limit, the used session ids and the step 14 gate are enforced in Rust.
- The app SHOULD ask the system to hide the pairing window from screen capture. This is best
  effort and no claim depends on it.
- Our own buffers are zeroised (§10). `snow` clears nothing. On both devices its copies of the
  one-time private keys, `code_secret`, the chaining key and the message keys stay in freed
  memory until they are overwritten. Someone who can read that memory can already read the
  vault key there. The added risk is for a recorded pairing, and only briefly.

### 15.13 Test plan

Each claim has a test that fails if the claim is false. For each one the author MUST also
remove the guard once, see the test fail, and say so in the pull request. "Hostile relay" is
a test relay that can drop, delay, repeat, reorder, swap, flip or invent any message or
answer. It runs against the real client code.

| Claim | Test that would fail if it were false |
|---|---|
| **PC1** Without the code nobody gets past M1 | A hostile relay sends M1 made with a wrong secret, a wrong `t_pub`, random bytes and an M1 from another session. T must end each session without asking for digits. The refusal must come from reading M1 itself, not from a later step. An M1 or M2 made with a low-order key is refused, also when the sender has the code |
| **PC2** An edited code fails, and the host shown is the host used | Change each field of the code in turn. The handshake must fail every time. N refuses a code whose address has a user name, query, fragment or backslash, or is not in the §15.3 form. T converts capital letters, a non-ASCII host, a final dot and a default port, and gives a reason for every address it can't convert. Whatever T converts to, N accepts, with the same host, port and path shown. A real listener at the shown address must receive the request, and a redirect to another address, or to another path at the same one, must not be followed by T or N. T makes no code for any of the "this computer" addresses in §15.3. A relay that answers `http` with a 308 to the same address with `https`: T makes no code and shows "Save the relay address with https://" |
| **PC3** A changed, dropped, repeated or reordered message reveals nothing and ends the session | For each of M1 to M6, every hostile action and a flip of every byte. Neither side continues, N saves nothing before staging (after staging, the "stops part-way" table applies), and T's roster is unchanged before step 10. Each case states its own expected result: a repeat of identical bytes is one message, a dropped reply is retried with the same bytes, and an M5 delivered after T closed is accepted by N until N's limit and refused after it. T never sends both M5 and a refusal |
| **PC4** The channel depends on `code_secret` | Known-answer test: the same keys with another secret give different M3 to M5. A test that has both private X25519 keys but not the secret must fail to decrypt |
| **PC5** One handshake per code | Two new devices use one code at the same moment, in both orders. Exactly one gets M2. Repeat with a hostile relay that delivers both M1 messages to T |
| **PC6** One try at the digits, and a wrong one shares nothing | All 9,999 wrong values against the comparison, and a sample through full sessions. No roster upload, no M5, and the right digits are refused afterwards |
| **PC7** Closing, locking, sleeping or 5 minutes ends it on T | For each event at each step before the roster upload, a hostile relay keeps the mailbox open and delivers valid messages. T must not continue. Uses an injected clock. The same on N, with its own limit. Closing while the upload is on its way: T sends M5 (or the refusal) once the relay answers, and then ends |
| **PC8** A replaced code wins only by chance, and reading it again adds no more than one guess | An attacker between T and N, allowed to choose values in any order the protocol permits, with a fixed seed. Run 100,000 sessions with the digits cut to two in the test, so there are enough wins to measure, and 1,000,000 with four digits and random hashes in place of handshakes. Success must be within 5 standard deviations of chance. Repeat with N reading the **same** code 60 times in one T session: N must refuse the second reading, also after N restarts. Repeat with 60 **different** attacker codes: success must match 60 guesses. Against a build without the commitment the attacker must win more than 90% of the time, which shows the test can detect the flaw. Separately, a peer that **holds the code** and reveals an `r_T` that does not match its commitment must be refused, and N must show no digits. The normal test run uses fewer sessions with the same limits. The full numbers are run before a release and after any change to §15.5 or §15.6. Repeat with five T sessions and five readings open at once: success must match 25 pairs. The test that fails if the commitment check is deleted is the authenticated false-opening test, which drives N's own verifier. The simulation's branch without a commitment only estimates the chance and does not test N |
| **PC9** T never signs a key the relay supplied | A hostile relay lists another key for N's `client_id`, and an extra device. The signed roster must hold only the old members and the M3 key. An existing entry for N with another key: no upload at all |
| **PC10** Nothing from one session works in another | Record a full session and replay each message, `device_sig`, `signin_proof` and `enrol_proof` in a second one. All are refused. **The second one has the same devices, keys, account, counter and email,** so that only the session and the list differ. Enrol the same device twice: the first sign-in proof must not use the second permission. Put an `enrol_proof` beside another validly signed list with the same counter: refused. **Two genuine exchanges with the same session id, tenant and keys,** which differ only in the handshake: neither proof works for the other. The proof and the list's signature held fixed while the list body changes: refused |
| **PC11** Enrolment needs T's device key, and the one-time sign-in works once and dies with the device or the password | Real relay and Postgres. In each commit order, the permission, the token family, the device's status and an already issued access token are checked separately; a `pair/finish` that commits before a password change gives a sign-in that the change then ends. **An upload that was prepared before a password change and arrives after it is refused, also when T made the change. The same after T signs out or is removed, and for an upload without an open permission. A device whose sign-in was ended can't open a session with an access token that still works. `POST /pair/session` against a password change, and against T signing out, stopped with hooks between its sign-in check and its insert in both orders: no permission is left.** An upload that also tries to activate another waiting device is refused. A valid token without `enrol_proof`, with another device's proof, or with a proof for another list is refused. `pair/finish` twice, after 10 minutes, with another key, and twice at once: one success at most. **Enrol, do not sign in, then remove the device: refused, also after it was approved again by password. Enrol, then change the password: refused.** `pair/finish` against a removal and against a password change at the same moment, stopped with hooks in both orders, leaves no usable sign-in. Check the lock order itself: hold the user row in another transaction, and `pair/finish` must wait there before it locks the device row. A build that locks only the device row must fail the password-change race. A `POST /pair/session` with a `session_id` that exists, in this account or another, is refused and the existing row is unchanged. Two sign-ins of the same device, issued in the same second, ended in either order: `POST /pair/session` works only with the live one. An access token without `sid` is refused. `enrol_proof` and the list's signature held fixed while the body, `counter`, `vault_key_epoch` or `active_devices` change one at a time: refused before any database change. A permission ended and made again with the same id, and a backup restored between upload and finish, inside and after the 10 minutes |
| **PC12** Races leave one valid roster | Two pairings at once, and a pairing against the removal of T and of N, stopped at each step with hooks. The roster verifies, the counter moves by one each time, and a removed device is never active. A retry after T, or T's key, was taken off the list must not sign. A list for another tenant or epoch, and another validly signed list at the counter T saved, must not be built on. N removed before T first reads the list, between that read and the upload, and after enrolment, also when N was on the list at the start: N does not come back. A pairing started after a removal works. Pairing right after signup builds on the nil-tenant first list; a nil tenant on any later list, on another first list, or on the new list is refused |
| **PC13** (removed) | The warning after unfinished sessions was dropped to keep the design small. The number is kept so that the others stay the same |
| **PC14** No device is added without the identity check | Call the command directly, without the window, with the check failed, cancelled, unavailable, or made for another session or another N. No roster is signed. Leave the window open at the code and at the digits: nothing is added without the check. With no saved fingerprint set, and with a changed one, T asks for the account password. With a hostile relay that accepts every password, a wrong one must still fail. Check by hand on a Mac and on Windows that the login password or PIN is not accepted. A relay that returns a wrap of the same key made with an old password passes with that password: the test records this limit |
| **PC15** Sync never starts on N without a yes to the step 14 question | With notes and without, on an attacker's relay that shows the user's own email. Call the command that starts sync directly while not confirmed, after "Not now", after a restart, from every background path, and in the last released app on the same data: nothing is pushed or pulled, checked at the relay. After "No" no session, vault key or anchor is left, and the sign-in is refused at the relay. With the relay out of reach, "No" still clears the device. The question names this device, its number, the relay, the email and the number of notes. T shows the same number with the device, also later in its list. An older entry with the same name on T shows another number or none. The device name is the same text on N and T for a long name, an empty one, one with only invisible characters and one with direction characters, also when a modified N sends them unchanged, and when N was already listed under an older name. A name of spaces, or one that reads like the rest of the question, stays visibly separate. After "No" on an attacker's account, pairing with the real account **on the same relay** works, or N offers "Start again as a new device" when it had its id before. "Yes" more than 15 minutes later, and after a restart, starts sync. A device whose id belongs to another account is offered "Start again as a new device", and pairing then works. A session saved by an earlier app syncs without the question. In YapStack on T, the number appears only in its own labelled place and only for a device T paired. A waiting device whose name, from the relay, contains the question's words and a number is shown separated like any name, and the number's place stays empty. "Not now", then a password change on another device, then yes: N shows "Sign in again" and syncs nothing. The same after N was removed. Yes right after a password change on another device, while the access token still works: no sync, "Sign in again". An old receipt with the same name and a colliding number, made on purpose, is covered by the 1 in 10,000 bound and the test says so |
| **PC16** N rejects a relay that disagrees with the grant | A hostile relay serves a validly signed older roster, a **newer** one that lists N, the same counter with another roster, a lower epoch, another salt, tenant or email, a list signed for another tenant, a roster without N, and one with N's id and another key. N stops and stages nothing. An anchor saved by an earlier app under another spelling of the address or email is found and compared. The same email in other capitals must be accepted. A grant with a higher counter but another tenant, salt or a lower epoch than the saved anchor: refused |
| **PC17** N gets the vault key only after digits and enrolment | Record the order of events over all flows. M5 never comes before both. A refused roster upload means no M5. An accepted roster with another signature than T's, or another id or key for this device, means no M5. This shows what T had seen, not that a dishonest relay kept it. The upload reply is lost and another device's list without N wins the same counter: no M5 |
| **PC18** Only active devices can read (PD2) | Real relay: pull, completeness, stream, snapshot and audio with pending, revoked and device-less tokens give 403. A stream open during removal is closed. The test lists every route, so a new one must be classified. A download link issued before the removal stops working when it expires |
| **PC19** Secrets stay out of logs, and are stored only where §15.12 says | Pair with marked values for each secret, also in runs that fail at each step. Then search each place separately: app logs, relay logs, crash reports and settings hold none of them. The relay's database holds the session id, the names, the public keys and token hashes, and nothing else on the list. The sealed stores hold what §15.12 allows and are not readable without their key. Per store: the relay's database already holds the account email, and N keeps used session ids for an hour; both are expected |
| **PC20** Old apps and relays fail clearly | The client against a relay without `pairing`, and the existing client test suite against the new relay. No automatic switch to password sign-in. Use the released programs, not only the test suite |
| **PC21** Stopping at any point leaves a state the user can repair | Stop T and then N before and after every step of §15.4, by ending the process and by losing each reply. The result must match the "stops part-way" table: no device with a key that is not on the list, no saved session that skipped a check, and a new pairing finishes and leaves one entry for the device, except after "No" on a device that had no id before, which makes a new one. Includes: a stop between any two writes while N answers yes and while it answers no, followed by a normal start. Includes: the upload succeeds but its reply is lost, the same mailbox write sent twice, and M6 lost. A stop during Yes after the device id was copied and before the session was published: the next start drops the record, ends the sign-in, and the user pairs again. A stop after publishing and before the record was deleted: the next start only deletes the record and the sign-in keeps working. Yes with the relay out of reach: the question stays, with the message. Yes after the relay refuses the renewal: "Sign in again". "Not now", then a password sign-in in the same app: the staged record is dropped and its sign-in ended, at once and after a restart. "Not now", then an older app signs in, moves the anchor forward and signs out, then Yes: refused. A stop after publishing and before deleting the record, then sign-out with an older app, then a start: the sign-in does not come back. `pair/finish` committed and its reply lost: N has no token and the relay's sign-in expires |
| **PC22** A device is told when a list it reads has a member that its last one did not | Pair with two other devices on the account, one of them offline. Each must show the notice when it next reads the list, keep it after a restart until dismissed, and show it when the relay's device list leaves the new device out. No notice on the device that did the pairing, on the new device's first read, or on the first read after an update from an app that stored no members. The relay adds the device while the other app stays open: the notice appears within 15 minutes, on an injected clock. A device added and removed again entirely between two reads |
| **PC23** Only an active device can decline, and only a waiting one | Real relay. A decline by a waiting, removed or device-less token is refused, and so is declining an active device or one in another account. After a decline the waiting device's access and refresh tokens cannot read or write notes. Decline and approve at the same moment, stopped with hooks in both orders: one wins, and the row and the signed roster agree. Decline a device, pair that same device, then approve a third one normally: the approval succeeds. A Decline that names an earlier request of the same device is refused and the newer request stays. Each answer in the §15.10 table is checked, including declining twice. After a decline the row holds no recovery window (`recovered_at` is empty). Any statement that moves a row out of `revoked`, also one written by hand, leaves `declined_at` empty. The app shows no Decline button for a waiting device that the signed roster lists. An approval prepared before a Decline and delivered after Ask again admits the device, as §15.10 says. A restored pending row that the signed roster already lists, through the relay API |
| **PC24** A declined device is told, and can ask again or recover | Decline it while it is online, and while it is asleep for longer than its access token lasts. The refused refresh carries `device_declined`. Both times it shows the declined message and not "sign in again". Asking again makes one waiting request. Recovery with the code succeeds after a decline. A decline that lands during a recovery is refused, and the recovery finishes. `declined_at` is empty after asking again and being approved, and after recovery. The last released app, waiting and then declined on the new relay: turning on sync is refused and the refusal is shown, and nothing is pushed, pulled or read, checked at the relay. On another device, the last released app no longer lists the declined one. In the app that first offers Decline, the setup window never moves on to "Turn on sync" after a decline. A relay that claims a decline for a device in the signed roster is ignored. Without `decline` in `/sync/info` the button is not shown. A removed device that uses the recovery code gets no grant and waits for approval, and a declined one gets it. #323 tests both: `recovery_works_after_a_decline_and_cannot_be_interrupted_by_one` and `device_removal_reauth_and_revoked_row_edges` |

Also required:

- **Known-answer tests** for §15.14 in `crates/yapstack-crypto`, run on macOS and Windows, and
  later from the iOS build of the same Rust code. One run of the vectors must come from an
  implementation that does not use `snow`.
- **A test of the trust model.** A device that was removed but kept the vault key signs a list,
  and a hostile relay serves it. Other devices accept it today. The test records that, and has
  to change when key rotation ships.
- **Fresh random values.** A test calls the functions the app calls, several times, and checks
  that the session id, the code secret, `r_T`, `r_N`, T's session key and both ephemeral keys
  differ each time. Tests that pick their own values cannot notice a draw that stopped working.
- **Fuzzing** of the code parser, M3 and the grant. They read data from outside.
- **An independent review** of the pairing and Decline parts of this section before their code
  is written, and of all the code before release. The PD2 relay change does not wait for this.
  The first half was done inside the project and by an external reviewer, whose findings are in
  this version. Another review of this version comes next.
- **A test with people** who did not build it, including planted failures: someone else
  connected first, a wrong number, a stranger's link on a new computer without notes, and a
  waiting device whose name reads like a device that was added with a number. If anyone
  adds the attacker's device or answers yes for the stranger's account, the design goes back
  for changes.

### 15.14 Test vectors

> Generated on 2026-12-13 by a throwaway program outside this repository using `snow` 0.10.3,
> `hkdf` 0.12, `sha2` 0.10 and `ed25519-dalek` 2. A second implementation written from the
> Noise specification in Python, without any Noise library, gave the same bytes, and so did a
> third in JavaScript. Random values are fixed here only to make the output repeatable.
> `refusal` is what T sends in place of M5, in the same session and with the same counter.

```
--- inputs (relay_url "https://relay.example.com") ---
t_priv                = 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f
t_pub                 = 8f40c5adb68f25624ae5b214ea767a6ec94d829d3d7b5e1ad1ba6f3e2138285f
code_secret           = 404142434445464748494a4b4c4d4e4f505152535455565758595a5b5c5d5e5f
session_id            = a0a1a2a3a4a5a6a7a8a9aaabacadaeaf
e_n_priv              = 606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f
e_t_priv              = 808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f
r_t                   = c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7d8d9dadbdcdddedf
r_n                   = e0e1e2e3e4e5e6e7e8e9eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeff
device seed           = 202122...3f (32 bytes, counting up from 0x20)
client_id             = 22222222222222222222222222222222
label, platform       = "Test phone", "ios"
--- code and handshake ---
code_bytes            = 00000001010000001968747470733a2f2f72656c61792e6578616d706c652e636f6d0000
                        0010a0a1a2a3a4a5a6a7a8a9aaabacadaeaf000000208f40c5adb68f25624ae5b214ea76
                        7a6ec94d829d3d7b5e1ad1ba6f3e2138285f00000020404142434445464748494a4b4c4d
                        4e4f505152535455565758595a5b5c5d5e5f
prologue              = 00000019796170737461636b2e706169722e70726f6c6f6775652e763100000001010000
                        001968747470733a2f2f72656c61792e6578616d706c652e636f6d00000010a0a1a2a3a4
                        a5a6a7a8a9aaabacadaeaf
M1                    = 675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f1a3df968
                        f0b4b045d22f8387d75d5436
c_t                   = c17b9c9ca87f92f0154b56d5cdedbd90a86be2a7bf920d912ca7288d200bad22
M2                    = 493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531ded10a85e
                        6980da79859ec1eebdc4eb721ba5cf28cdd6228a8cdfbf5c77e37a0cc28762c8f07f0d34
                        2e109412174d8eb0
h                     = ce8f1b1fee7aafdaa3008cdf99ad7488f93def62bc741da44292122444072163
--- channel messages ---
device_pub            = 29acbae141bccaf0b22e1a94d34d0bc7361e526d0bfe12c89794bc9322966dd7
device_sig            = 83ea2cbfc23512f9b73ed334e8c423c18c9d18a123819a8a557858b5fc0a1b5db12ae75d
                        b68458a42e62bd23f5e6e0e96091f966ee0a85aeb950c5f4d3daff02
M3                    = 3c52c47bd594c708eb7bcef9c476f651dd5a704477fb8dcf5e499db76c81baec8a5bdd9b
                        d112a69946a7fba942131c43de5ecb5b3a284dc9a204f120d2035df37b9c00b3e8f0d00a
                        c3cb27f4c4ef1bfb42ebee95cbf30d8a2ff90f198c0cbd85769e2af37b47948985c46eaa
                        f08d34c2cf082ed1b55ac61e097bad4a4ad728bfecd7d85de64e822193b7b47236269453
                        c9a8634fcf09b25ecaabcec6748d81dee60e7bd28f386357f21192bd84b777f229d30377
                        373a0535f9a22465779240095e841a8c434693ae8a21
M4                    = d04e9369e4b85d679cb723b6b97a219d4f43063d134ff9ddad99c7174975f839d72d5174
                        742009055f842f2c4abc63b48b92cb2b6eb7c42515
digits_okm            = b2b92c8b12d8da07   -> digits "1735"
--- grant: tenant_id 11..11, "user@example.com", vault_key 1011..2f, epoch 0,
    salt_enc 9091..9f, roster_signature d0d1..ff0001..0f (64 bytes, counting up from 0xd0) ---
grant_plain           = 000000010500000001010000001011111111111111111111111111111111000000107573
                        6572406578616d706c652e636f6d00000020101112131415161718191a1b1c1d1e1f2021
                        22232425262728292a2b2c2d2e2f00000004000000000000001090919293949596979899
                        9a9b9c9d9e9f00000040d0d1d2d3d4d5d6d7d8d9dadbdcdddedfe0e1e2e3e4e5e6e7e8e9
                        eaebecedeeeff0f1f2f3f4f5f6f7f8f9fafbfcfdfeff000102030405060708090a0b0c0d
                        0e0f
M5                    = ed230806801f31747a136b5e7e799a77aad65ac0f008ff739dc64773af4a367dbb80df00
                        18c2223f64fd1734f29b9ab7676c51d22525164c3eb157a0c68e763b93a94f6b187e1033
                        393c69e582fe67790631839c14710371a7b015c1ec37cf81109490bafcb1b1738056925a
                        37cb9bcd47c43f7af6e4351cdaf5fa8ea8eedb1000cd22a2fd05f10df3e9a9d6159f90d5
                        a94191a3b16f6cc4418b188e1405febb51882a6f81ccb9eb6be4449d0c400ac8584455c7
                        e91af992862bacca7c3f0c6a8815fe9a7c71
refusal               = ed230806821f31747a13c22d245d39a8232d2911788a111c9a9f
M6                    = b9458be1e38eaaa1748afeb6ec97f7945353176173
--- proofs: approver seed 5051..6f, approver_client_id 33..33,
    roster_digest e0e1..ff, and session_id, h, tenant_id, client_id and
    roster_signature as above ---
approver_pub          = 3f7708d5f5cc2bc633b59d2b3a2ed92e7479220c6f08ade208bebcd8580ab93b
enrol_proof           = 31a34546250aaf04ce28a874c2865c7980649443a1981d4ae5ff5aed169e8302798ca457
                        a908f8dcfe14ef6346d891fd56857e6c5578e99241f2169c40701103
signin_proof          = 330fe2e85592cd1d4718d4cb0ab8442fb8cb6cbcd96f446762f7bf591d4a9f6cd33feea3
                        4f716e40ddf6bb5742cc59af17d7f97bf43315b3f4f107d55d5dcc07
```

### 15.15 Build order

All steps are merged and shipped in 1.0.0-alpha.15. Each was its own pull request, reviewed before
the next one that depended on it. #306 and #320 merged first. The migrations are 0016 for Decline, 0017 for the request id and
0018 for pairing.

1. Relay: reads need an approved device (PD2).
2. Relay: Decline (§15.10): #323.
3. Relay: the sign-out route (§15.8): #329.
4. Desktop: the saved device list only moves forward, and one account has one anchor however its
   address is spelled: #333.
5. Shared crypto: the code, the channel, the digits and the test vectors (§15.3 to §15.7).
   #324. It reproduces the §15.14 vectors.
6. Relay: pairing (§15.8): #332 and #338.
7. Desktop: Decline and the "a device was added" notice (§15.9, §15.10), with #321: #341.
8. Desktop: pairing, on Mac and Windows together, with the `http` warning from #316: #342 (the
   engine), #347 (the staged record and the start-up rules), #349 (the identity check), #350 (the
   commands and screens).

Phones follow only after key rotation and a replaceable recovery code (PD8, §16).

### 15.16 References

- T. Perrin, *The Noise Protocol Framework*, revision 34: §7.5 and §7.7 (NK), §9 (psk), §11.2
  (handshake hash).
- S. Vaudenay, *Secure Communications over Insecure Channels Based on Short Authenticated
  Strings*, CRYPTO 2005.
- RFC 6189 (ZRTP) §4.4.1.1, hash commitment for short authentication strings.
- RFC 5869 (HKDF), RFC 7748 (X25519), RFC 8032 (Ed25519), RFC 8439 (ChaCha20-Poly1305),
  RFC 9180 (HPKE).

---

## 16. Vault-key rotation and a replaceable recovery code (amendments A13 and A14)

> **Status: owner-ratified 2026-12-28, after independent review. Of A14, this is built:** the
> relay routes `POST /auth/password/check` and `GET` and `PUT /auth/recovery-code`, migration 0020,
> and the desktop commands of §16.7, for epoch 0 and v1 wraps. The screen is SYNC_SPEC §10.1. Of
> A13, the apps have only step 1 of the build order: the key check of §16.2 without the keyring, `next_epoch`
> (§16.9), and the fixed epoch of `PUT /devices/roster` (§16.6). The shared crypto of step 4 and
> the relay of step 5 are built too, but no app uses them. Of step 6, the sync engine has the
> reading of §16.3 and seals the unsent changes of §16.9 again, and the shared client follows a
> change (§16.5, §16.9); no app calls that or has an earlier key yet. No key changes yet.
> `wrap_hash` (§16.6), and in §16.7 "What the app may say" and what counts as a change, were
> owner-ratified 2026-12-29.
> A13 (rotation) amends §4.2 to §4.4, §7.4 and §7.5. A14 (recovery code) amends §6.3 and §15.10.
> Until a part is built, the apps and the relay behave as those sections described before.
> Decisions are KD1 to KD10, claims KC1 to KC18.

Both are needed before a phone may sync (PD8). `K_e` is the vault key at epoch `e`. The **rotator**
makes the new key, `K_to`, and a **receiver** is any other device that stays. `LP`, the envelopes
and the encodings are those of §1 and §5; `u32be` and `u64be` are fixed-width big-endian integers.
Binary values travel as standard base64 in JSON.

### 16.1 Decisions

Ratified with the amendments. KD8 carries out the owner's PD8.

| # | Decision | Reason |
|---|---|---|
| **KD1** | Data keys are **not** re-wrapped. Old vault keys stay in a **keyring** sealed under the newest one. Replaces §4.4 step 4 | Re-wrapping hides nothing from someone with `K_e` and the old ciphertext. It changes stored bytes, which push refuses under a used `client_seq` (`sync/push.rs`), and audio is addressed by its hash, so every recording would be uploaded again |
| **KD2** | The rotator seals the new key to each remaining device | §4.4 doesn't say how they get it. They keep no `master_key`, and sealing it under `K_e` would hand it to the removed device |
| **KD3** | The epoch is bound into both wraps, and a new key must prove that it follows the one an install last verified | Without the first, a holder of `K_e` can claim any epoch. Without the second, two keys with one number look alike |
| **KD4** | Every rotation makes a new recovery code | No device keeps the code, so the new key can't be wrapped under the old one |
| **KD5** | Remove removes first, then rotates | The removed device can't hold up either half |
| **KD6** | Any active device may replace the recovery code after the PD1 identity check | A password-only rule would keep the last row of the §15.10 table |
| **KD7** | Readers ship before rotators, and the relay refuses rotation until every recent device reads | Older apps call a list signed with the new key forged. The check and the raise are part of the rotation, so an account is never closed to older apps without a new key |
| **KD8** | A phone is admitted only when every active device is at level 2 | PD8. An account with a phone can then rotate |
| **KD9** | A recovery sign-in doesn't rotate by itself. The app then offers to remove devices | A new device can't tell lost devices from others. The user can |
| **KD10** | Changes sealed with an old key stay accepted, and the history is not sealed again. So a removed device that works with a dishonest relay can still add, change or delete notes (§16.11). **Accepted by the owner, 2026-12-28** | Sealing it again costs a full upload of the library, a relay that can swap the history in one step, and a rule for devices that were asleep |

### 16.2 Wraps, and accepting another key

```
wrapped_vault_key_password = committing_seal(K_root = master_key, pt = K_e,
        aad = LP(version, "yapstack.wrap.vault.pw.v2",  tenant_id(16), e(u32be)))
wrapped_vault_key_recovery = committing_seal(K_root = recovery_key, pt = K_e,
        aad = LP(version, "yapstack.wrap.vault.rec.v2", tenant_id(16), e(u32be)))
```

- **Epoch 0 keeps the v1 wraps of §4.2, and a v1 wrap always means epoch 0.** Above 0, only v2 is
  written or accepted. This holds for signup, password change, recovery-code replacement and
  rotation, so older apps can still sign in to an account that never rotated.
- A sign-in or recovery opens the wrap with the AAD for the epoch **the served list names**, and the
  list MUST verify under the opened key. If either fails, it stops.

**The key check.** An epoch number doesn't identify a key: a rotation that failed, or a restored
relay, can leave two keys with one number. So the account's anchor gains `list_key`, the public key
(§7.2) of the list it saved. At every sign-in, recovery and pairing, **before anything is stored**,
the app derives the list key from the vault key it was given:

- **Same as the anchor's:** the list MUST also name the anchor's epoch. If the list is then older
  than the saved one, or another one with the same counter, a sign-in shows the prompt of §7.4, at
  any epoch and also over a sign-in that is still there: no key can be lost by accepting it.
- **Different:** `wrapped_keyring` (§16.3), which comes with the sign-in answer, MUST open under the
  new key and contain an entry whose key gives the anchor's `list_key`. Only a device that held the
  earlier key can have made it. An entry with the anchor's epoch and another key proves nothing. The
  proof is enough whatever the numbers are, also when the new epoch is the anchor's or a lower one.
  At a password or recovery sign-in the new key came through a wrap that only the password or the
  recovery code opens. At pairing it came from the other computer, and a lower number is no warning
  there: whoever can make such a keyring can pick a higher number just as well. Following a
  change without a sign-in still stops at a lower epoch (§16.9). With an older list, a proven key
  gets the prompt of §7.4 about that list at a sign-in, and pairing stops.
- **Different, without that proof:** pairing stops. A password or recovery sign-in shows the restore
  prompt of §7.4, always with the separate confirmation, whatever the epochs and counters are. If
  the user accepts, the install opens a key-change record with `hold` (§16.8) and pushes nothing
  until it is done, because it can't tell a real restore from a pretended one.

This replaces a comparison of epochs, including the one in §15.7. Anchors saved by earlier versions
have no `list_key`. A signed-in install fills it in at start, from the vault key in its session. A
signed-out one has no key to compare, and neither has an install with **no anchor**: the first key
they accept becomes the anchor's (§7.4 C2). The counter and removed-device rules of §7.4 still apply
wherever there is an anchor.

**At pairing** the new key comes from T, in the grant, and the keyring from the relay (§15.7).

- *What the proof shows:* whoever made the keyring had both the grant's key and the anchor's. So the
  key was changed by someone who had the account's earlier key, and the relay can't have made it up.
- *What it doesn't show:* who that was, that it is the account's latest key, or that T is the user's
  device. A removed device that has the anchor's key can make a keyring like this under a key of its
  own. No wrap stops it here. It can read no more than without the proof: with a code of its own and
  the relay's help it can hand over the anchor's key itself, and then there is nothing to prove. What
  stops both is the question in step 14, and the list rules of §7.4, which the proof doesn't replace.
- *What is different afterwards:* when the user signs in to the real account with the password, its
  keyring has the anchor's key, but not one that the removed device made. So after a handed-over
  anchor's key the sign-in goes on, or asks about an older list or a removed device (§7.4). After a
  key the removed device made, the real account is the one without proof, and the user gets the
  restore prompt. Before step 7 a device that is still signed in stops instead (§16.12).
- *When the user signs out and pairs with the real computer instead,* pairing has no prompt, so where
  the password sign-in asks, it stops:

  | The removed device gave N | Pairing with the real computer | The password sign-in |
  |---|---|---|
  | A key of its own | Always stops, also with a newer list | The restore prompt |
  | The anchor's key, and a list with the real computer | Goes on, or stops if the real list is older, or another one at the same counter | Goes on, or asks about that list |
  | The anchor's key, and a list without the real computer, which N knew | Stops, also with a newer list: for N, the user's own computer was removed | Asks about the removed device, with the separate confirmation |

| The keyring of the sign-in answer | N |
|---|---|
| Opens and has the anchor's key | Goes on |
| Opens and doesn't have it | Stops if the anchor names another key than the grant's, as without a proof. This is also the case after a relay was restored from before the anchor's key |
| Is an older one | It is sealed under an earlier key, so it doesn't open |
| Doesn't open, or is missing above epoch 0 | Stops, with or without an anchor |
| Is missing at epoch 0 | There are no earlier keys. Another key in the anchor stops it |
| Is there at epoch 0 | It must open, and is a proof like any other if it has the anchor's key |

Every stop comes before N stages anything. N ends its sign-in, and its anchors stay as they were.

**As built up to step 6.** When another key isn't proven, pairing stops and the password sign-in is the
way on. The record with `hold` comes with step 7, and until then §16.12 says what a sign-in does in
the last case. A list under the anchor's key that names another epoch is refused without a prompt,
because no backup explains it. A key that is known from another account at the same address and
email, forgotten or not, is refused too: every account has keys of its own. Sign-in, recovery and
pairing share this check, and it looks at the earlier keys as well. An anchor without a `list_key` has
no key to compare, so there only its removed devices count (§7.4). There is no way past this stop in the
app, and no honest way into it: an account that is made again on a relay gets a new key, and a restored
one keeps its tenant.

**A sign-in in place** is one over the sign-in of the same account that is still there. The key is
also compared with that sign-in's own, because the user can have forgotten the anchor. The earlier
keys of both are kept. Accepting a list keeps every key and, signed out too, every device that any
anchor had as removed. An unsent change is sealed again only after the sign-in is stored.

The key is compared with **every** anchor of the address and email that isn't forgotten, whatever
tenant it names: the relay chooses the tenant, and with a recovery code the salt too. A forgotten
anchor is compared where §7.4 says it still counts. If the anchor of a signed-in install has no
`list_key` yet, the key of its session is compared instead.

A signed-in device, and one whose pairing waits for Yes, changes its key only through §16.5. It
refuses a list that verifies under its key but names another epoch.

**What is left.** An install with no key to compare, or whose anchor still has `K_e`, can be given
the old wrap **with** an old-epoch list, which the removed device can extend, or another key the
removed device knows, if a dishonest relay has a wrap for it. It then works in reach of the removed
device. An install whose anchor has a key the removed device never had refuses all of this, unless
the user accepts it as a restore.

A dishonest relay can also serve an earlier list under the key the install has, one from before a
device was added or removed. If a removed device is on it, §7.4 catches that; the prompt shows the
rest. And with a removed device that knows an **earlier** key of the account, it can build a list and
a keyring under a key of their own that contain that earlier key. That is no proof for an install
that has moved on, because its own key isn't in there. It is one for an install that still has the
earlier key, but there the wrap stops it: they would need the password or the recovery code to make
one that opens.

Saving a list without that prompt overwrites one entry and keeps only the removed devices of the
furthest list saved for the account, so a removal known only from the overwritten entry, if that one
was behind, is forgotten. The same goes for the removed devices of another account at the same
address that the person forgot, if its entry is the one overwritten.

A sign-in is saved before its anchor. If the app stops between the two and the person signs out
before the next list check, the sign-in's higher counter is lost, because signing out leaves the
anchor on the last list whose devices it knows: with the sign-in at 12 and the anchor at 9, list 11
is then taken without the prompt.

### 16.3 Rotation

| Item | On rotation |
|---|---|
| Vault key | 32 new random bytes |
| Epoch | `to_epoch = from_epoch + 1`, where `from_epoch` is the current list's. Above `u32::MAX` the app refuses |
| Signed list | Same format and **the same devices**, all of them confirmed by the user (§16.8). Counter + 1, `vault_key_epoch = to_epoch`, signed with the key derived from `K_to` (§7.2) |
| Both wraps | New (§16.2), the recovery wrap for a new code, with a new recovery salt and verifier |
| Keyring | New (below) |
| `salt_enc`, password, password verifier, device keys, client ids | Unchanged |
| Stored changesets and audio | Unchanged |
| Sign-ins | Those of waiting devices, and those that name no device, end. All others stay |

**The keyring** holds every vault key the rotator has ever held for the account, except `K_to`:

```
entry           = epoch(u32be) || vault_key(32)                            # 36 bytes
keyring         = entries in strictly ascending byte order
wrapped_keyring = committing_seal(K_root = K_to, pt = keyring,
                                  aad = LP(version, "yapstack.wrap.vault.keyring.v1",
                                           tenant_id(16), to_epoch(u32be)))
```

Two entries MAY have the same epoch, which can happen after a relay restore. The key check (§16.2)
compares keys, so that is safe. A device that kept running with the lost key finds out at its next
list check, within 15 minutes (§15.9). What it pushed meanwhile opens once it has signed in in place
and changed the key, which puts its old key in the keyring. **Limit:** if the user signs out
instead, and no keyring has that key, other devices can't read what was sent under it, although the
relay counts it as delivered. The relay keeps only the newest keyring, at most 64 KiB, which is
about 1,800 keys. Remove checks that there is room before it removes.

**Keys on a device.** The session holds the current key and the keyring. Every adoption and every
sign-in over an existing session of the same account **adds** to them and drops none. Signing out
deletes them all, and the next sign-in gets back what the relay's keyring holds.

**Reading.** Changesets and audio carry no epoch, so a device tries the current key, then the
others, newest first, each with its own epoch in the wrap AAD (§4.2). Code MUST try keys and MUST
NOT look one up by epoch number, for changesets, unsent changes, audio and keyring entries alike,
because two keys can share a number. A wrong key fails at the data-key wrap, before any content is
opened. For audio that wrap is at the start of the blob, so nothing is downloaded twice. If the
commitment of that wrap (§1.3) fits none of the device's keys, the app has the keys compared (§16.9),
tries the same blob once more and then says that the key is missing, while every other failure is
reported as damage. **Writing** uses the current key only. **Snapshots** are written and accepted
only under the current key.

### 16.4 The envelope for each device

One for every device on the list, the rotator included:

```
psk      = HKDF-SHA256-Expand(prk = K_from, info = "yapstack.rotate.psk.v1", L = 32)
prologue = LP("yapstack.rotate.envelope.v1", tenant_id(16), from_epoch(u32be), to_epoch(u32be),
              recipient_client_id(16), recipient_ed25519_pub(32))
envelope = the single message of Noise_Npsk0_25519_ChaChaPoly_SHA256, payload = K_to(32)
         = e(32) || ciphertext(32) || tag(16)                               # 80 bytes
x_pub    = the Montgomery u-coordinate of the recipient's ed25519_pub (RFC 7748 §4.1)
x_priv   = SHA-512(ed25519_seed)[0..32], clamped (RFC 7748 §5)
```

The removed device knows `K_from`, and so `psk`, but no recipient's `x_priv`. Someone who records
everything and breaks X25519 later still lacks `K_from`, unless they also have the old vault key.

**Rules for the converted key:**

- `x_pub` and `x_priv` equal those of libsodium's `crypto_sign_ed25519_pk_to_curve25519` and
  `crypto_sign_ed25519_sk_to_curve25519`, pinned by a shared vector.
- The rotator takes `ed25519_pub` from the confirmed devices only (§16.8), and refuses one that
  doesn't decode, has small order or is outside the main subgroup.
- Both sides use the X25519 step that refuses an all-zero result (`pairing/dh.rs`, §15.5).
- Every signature by a device key is checked with strict verification, as A10 and §15.8 do today.

> **One key for signing and key agreement: argued, not yet checked against the paper.** Noise
> revision 34 §14 says a static key should not be used outside Noise. This departs from it: the same
> key signs sign-in, pairing, rotation and recovery-code proofs. The case for it is Thormarker
> (§16.12), by its abstract: joint security in the random oracle model for Ed25519 and an X25519-based
> KEM with a KDF similar to HKDF-Extract. Neither the author of this section nor its reviewer has
> read the paper. That it covers this construction, and that its result carries over to `Npsk0`, is
> argued only. Someone MUST check both against the paper before any device changes a key (step 7 of
> §16.12). The argument needs these conditions:
>
> - The device key MUST NOT get a second Diffie-Hellman use: no raw output, no other Noise pattern,
>   and no KDF that leaves out the transcript.
> - Signing MUST stay standard, deterministic Ed25519 (RFC 8032).
>
> A limit: against the removed device the `psk` adds nothing, because that device can compute it.
> There the result rests on the Diffie-Hellman exchange alone.

### 16.5 What a receiver checks

It fetches `GET /account/keys` (§16.6) and changes nothing unless all of this holds:

1. The envelopes form a chain from its epoch to the relay's current one: each `from_epoch` is the
   `to_epoch` before it, and each `to_epoch` is one higher.
2. Each envelope opens with the key the one before it gave.
3. The current list verifies under the last key, names that epoch and this account, lists this
   device with its own key, has a higher counter than the last list it saved, and brings back no
   device it saw removed (§7.4, with its rule for a device that is still signed in). Devices it
   hasn't seen before get the "was added" notice (§15.9).
4. `wrapped_keyring` opens under the last key and contains every key of the chain before it, with
   the same bytes.

The rotator doesn't sign separately. The list and the keyring are both made with the last key and
name its epoch, so records can't be mixed. Checking the device signature of `proof` (§16.6) against
the receiver's saved list would add something for a device that saw the removal: the removed device
would first have to get a device of its own onto that list, which raises the "was added" notice. It
isn't used, because it isn't one comparison: the relay would have to keep every signed field of each
rotation, and a rotation by a device added while the receiver was asleep would fail.

**Limit: a receiver that still has `K_from`.** Until it adopts the new key, the removed device and a
dishonest relay can give it a rotation of their own, even if it has heard of the removal, to a key
they know and a list with devices they chose. It then stays on that separate history until the user
signs it in or pairs it again. Today they can do the same with a list alone (§15.9).

A device whose pairing waits for Yes (§15.4) is such a receiver, for as long as it waits. The question
doesn't help there: the number belongs to the pairing, so the user's other device shows it whatever
the relay answers. At epoch 0 the relay can also claim to have no such route, and the device then
starts under `K_from`.

**When it doesn't work.** A network error, or an epoch that moved during the fetch, is retried from
the start. A check that **fails** stops sync, says so, and offers the password sign-in, over the
session that is there, which gives the current key through the wrap. A device that was moved to a
separate history always gets the restore prompt there (from step 7 of §16.12), because the real
keyring doesn't contain the key it was given. Its counter may be above the real one, which that
prompt covers too. The device never goes on under the old key. One whose pairing waits for Yes has no
session to sign in over, so it drops the pairing and asks for a new code (§15.4).

### 16.6 Relay

All new routes need the token of an **active** device with a live sign-in (`require_live_sign_in`).
The two that take the password use the sign-in limit of `POST /pair/password`, the others the
per-(tenant, IP) limit.

| Route | Rules |
|---|---|
| `POST /auth/password/check` | `{auth_key}` → `{wrapped_vault_key_password}`, or 403 `wrong_password`. The app goes on only if the wrap opens to the key it holds. If not, this device isn't on the account's key, and sync stops as in §16.5. Used before a removal, a rotation, a password change that takes the current password and, where PD1 falls back to the password, a new recovery code |
| `GET /auth/recovery-code` | `{version, wrap_hash, saved, changed_at, changed_by}`, where `wrap_hash` is `SHA-256(wrapped_vault_key_recovery)` |
| `PUT /auth/recovery-code` | §16.7 |
| `POST /auth/recovery-code/saved` | `{version}` → what `GET` returns, with `saved` true. The user confirmed the code. Twice is fine. 409 `recovery_code_changed` if it isn't the current one |
| `GET /account/keys?after=<epoch>` | `{vault_key_epoch, device_list, signature, wrapped_keyring, envelopes}`, read in one transaction. `envelopes` are the caller's own, `{from_epoch, to_epoch, envelope}`, with `to_epoch > after`, ascending |
| `POST /account/rotate` | Below |

`/sync/info` gains `recovery_code: 1` and `key_rotation: 1`. An app that doesn't see them doesn't
offer the action. Without `recovery_code`, Remove and a password change work as today, without the
password check, but only at epoch 0. A relay that has rotated has the route.

**`POST /account/rotate`** carries `from_epoch`, `device_list`, `signature`, `current_auth_key`,
`wrapped_vault_key_password`, `wrapped_vault_key_recovery`, `recovery_auth_key`,
`wrapped_keyring`, `envelopes` (`[{client_id, envelope}]`, ascending by client id bytes) and
`proof`. It answers `{vault_key_epoch, recovery_version}`, with the version of the new recovery
code:

```
proof = Ed25519.sign(device_sk, LP("yapstack.rotate.v1", tenant_id(16), client_id(16),
          from_epoch(u32be), to_epoch(u32be), signature(64), wrapped_vault_key_password(105),
          wrapped_vault_key_recovery(105), SHA-256(recovery_auth_key)(32), SHA-256(wrapped_keyring)(32),
          client_id_1(16), envelope_1(80), client_id_2(16), envelope_2(80), …))
```

In one transaction:

1. Lock in the order of §15.8: user row, capability floor and list row `FOR UPDATE`, then the device
   rows. Check the caller.
2. **The level check.** A caller whose own header says less than level 2 gets 426
   `update_required`, before the others are looked at. Then every other active device seen in the
   last 30 days (ADR 0006 §5) must report level 2 or more, else 409 `sync_capability_blocked`,
   which names those that don't. (alpha.14 and alpha.15 take any 409 on a device list for "the
   list changed" and send it again.)
3. `from_epoch` is the stored epoch and the new list's counter the stored one + 1, else 409
   `rotation_conflict`.
4. `current_auth_key` matches the verifier, else 403 `wrong_password`.
5. Read from the list's own bytes: `to_epoch` is the stored epoch + 1, and the devices are exactly
   the stored list's: the same whole entries, in any order. Each is active, and has one envelope.
   Lengths are right. Else 400.
6. `proof` verifies with the caller's stored key, else 403.
7. Raise the floor to 2 if it is lower. Write list, wraps, recovery salt and verifier, keyring and
   envelopes. Raise the recovery `version` by 1, set `saved = false`, and set `changed_at` and
   `changed_by` to now and the caller. End the sign-ins of §16.3.
   Clear every recovery grant and 15-minute password waiver. Delete the account's pairing
   permissions.
8. Commit, then wake the account's streams.

The relay can't check what is inside the wraps. The rotator MUST open both wraps, the keyring and
its own envelope from the exact bytes it is about to send.

**Changes to existing routes**

| Route | Change |
|---|---|
| `PUT /devices/roster` | Refuses any epoch but the stored one with 409 `key_epoch_stale` (built) |
| `PUT /devices/roster` | When it makes a device active whose platform is `ios` or `android`: the level check above, in the same transaction and with the floor locked `FOR UPDATE` after the user row, then the floor rises to 2. This covers pairing, approval and recovery (A7). The platform is self-reported, so it guards against version mistakes only |
| `POST /auth/signup` | An account that a phone creates starts at floor 2 |
| `POST /sync/push`, `POST /audio/presign`, `POST /snapshot/presign` | Header `X-YapStack-Key-Epoch`, absent = 0. If it isn't the stored epoch: 409 `key_epoch_stale` with `vault_key_epoch`. A plain read is enough: a request that passes just before a rotation leaves content the keyring still opens |
| `GET /sync/pull` | The answer gains `vault_key_epoch` |
| `GET /devices/roster` | Below a floor of 2 or more: 426 `update_required`, by the same header as sign-in below. Today it has no level check, and an older app would call the new list forged. `GET /devices` stays open |
| `PUT /auth/password` | Gains `vault_key_epoch`, absent = 0, compared under the user row lock, else 409 `key_epoch_stale`. Otherwise a device that is behind could replace the wrap with an old key |
| `POST /auth/login/finish`, `POST /auth/recover` | Read wrap and list together, under the user row lock. Recovery checks its verifier again there, as password sign-in does. Once the credential is right, and only when the floor is 2 or more, an app that reports a level below it in `X-YapStack-Sync-Capability` (absent = 0) gets 426 `update_required`, and no device or sign-in is made. Older apps send no level here, so a floor of 1 must not refuse them |
| `POST /auth/login/finish`, `POST /auth/recover`, the pairing sign-in | The answer gains `wrapped_keyring`, absent at epoch 0. It goes to waiting devices too: they get the current key in the same answer, and no content |

`key_epoch_stale` MUST NOT be sent as `conflict`, which makes a client drop its unsent changes
(`transport.rs`).

**Migrations**, both additive. 0020: on `users`, `recovery_version` (bigint, default 0),
`recovery_saved` (boolean, default true), `recovery_changed_at`, `recovery_changed_by`. 0021:
`wrapped_keyring` on `device_roster`, and table `vault_key_envelopes` (`workspace_id`, `to_epoch`,
`client_id`, `from_epoch`, `envelope`), keyed by the first three, under row-level security.

### 16.7 Replacing the recovery code (A14)

It changes no vault key and works on its own. It never needs the old code, so a paired device that
never saw one can do it.

1. The user passes the identity check of PD1. A login password, PIN or passcode doesn't count.
2. The app makes a new code (§6.1), derives both keys (§6.2), checks that the current list verifies
   under the vault key it holds, wraps that key (§16.2) and opens the wrap again.
3. It shows the code, and the user confirms having saved it.
4. It sends `PUT /auth/recovery-code` with `{version, vault_key_epoch, wrapped_vault_key_recovery,
   recovery_auth_key, proof}`, where `version` is the current one + 1:

```
proof = Ed25519.sign(device_sk, LP("yapstack.recovery.replace.v1", tenant_id(16), client_id(16),
                     version(u64be), vault_key_epoch(u32be),
                     SHA-256(wrapped_vault_key_recovery)(32), SHA-256(recovery_auth_key)(32)))
```

The relay locks the user row, then the device row. It requires the stored epoch (else 409
`key_epoch_stale`), the next version (else 409 `recovery_code_changed`) and a valid proof (else
403). It replaces wrap, salt and verifier together, sets `saved = true`, and clears every recovery
grant and password waiver. The current version with the same wrap and a matching `recovery_auth_key`
succeeds and changes nothing, so a lost reply can be retried. The old code works until the commit.

**What the app may say.** It says that a code works, or doesn't, only when the
relay's answer proves it. It records that a code was sent before it sends it, and keeps the record
until an answer settles it. `GET` and `PUT` return `wrap_hash`, the hash the proof signs, which names
the code: two codes can have one version, when two requests race or a relay is restored. A sent code
that isn't the current one is settled once its version is taken. Until then the user keeps both
codes. `wrap_hash` can't test a guess at a code, because the wrap has a random nonce.

**Password and code both lost, one device left.** Replace the code there, sign in with it on the
same device (A7), and set a new password within the 15 minutes A9 allows. A device without a
fingerprint or face check still can't, as PD1 intends.

**Limits.** The relay sees only the device's signature, not the identity check. So a changed app or
malware on an active device can replace the code and then the password, and lock the user out. It
already has the vault key. Other devices MUST therefore show that the code was changed, and on which
device. The old code **and** any copy of the old wrap, such as a relay backup, still open the key
inside (§6.3). Until a rotation that is the current key, so every note, new ones too. A rotation
ends that for new content only.

A code other than the last one a device knew is a change, also when its version
is lower or the same, as after a relay is restored from a backup. A device that joins the account
starts from the code it finds.

### 16.8 Removing a device

| Step | What happens | If it fails |
|---|---|---|
| 1 | The user picks the device, confirms the ones that stay (below) and enters the password, which is checked (§16.6). One sentence: "If someone with [name] may know your password, change it first." A second says that the current recovery code will stop working. The app then saves the **key-change record** | Nothing changed |
| 2 | **Remove:** `PUT /devices/roster` at the same epoch, as today. From here the relay refuses the device | "[name] was not removed" |
| 3 | **Rotate:** `POST /account/rotate` | "[name] was removed. The key change isn't finished", with Try again, or the name of the device that has to update first |
| 4 | Save the new key, delete the record, restart the sync lanes (§16.9) | §16.10 |
| 5 | Show the new code. When confirmed, `POST /auth/recovery-code/saved` | While `saved` is false, every device offers "Make a new recovery code" (§16.7) |

A relay without `key_rotation` ends at step 2, without a record. **Change the key** on the Sync page
runs the same steps without a removal, on any active device. It also covers devices removed before
this version, or by another device that never finished.

**The key-change record** is one entry in the account's anchor:

| Field | Meaning |
|---|---|
| `targets` | The devices to remove. Empty for a key change alone |
| `confirmed` | Client id and device key of every device that may get the new key |
| `hold` | Push nothing until this is done. Set by an accepted restore (§16.2) and by another rotation (below) |
| `sent` | The `list_key` of the last `K_to` it sent |

The current list tells how far it got: a target that is still on it is removed first, and once none
is, the rotation is due. So a lost reply to step 2 needs no rule of its own, also when another
device rotated meanwhile. A second removal adds to the same record. The record is deleted when this
device has saved the `K_to` of `sent`, or when the user gives up while `hold` is off and every
target is still on the list. Nothing else ends it, signing out included. Until then the Sync page
offers to finish, and asks for the password again.

**Who gets the key.** *The app shows the name of every device that will keep access, and the user
confirms that all of them are theirs. A device with an open "was added" notice (§15.9) is marked as
new.* Names are chosen by the devices themselves. A known device whose key changed raises the same
notice, because the notice compares keys. The rotator MUST seal `K_to` to no device outside
`confirmed`. It compares the list it is about to sign **before every attempt**. If the list has
another id, or another key for a known id, it stops, shows that device and asks; the user confirms
or removes it. Fewer devices are fine. If `confirmed` is empty, as after a restore, it asks.
Otherwise the removed device, which still holds `K_e`, could add one of its own after the removal.
The removal doesn't wait for this, because it hands out no key.

**Another rotation came first.** If the epoch moved to a key that isn't the one in `sent`, and
`sent` isn't in the chain either (§16.5), the device adopts the other key, sets `hold` and rotates
once more from there. It MUST NOT count the other rotation as its own: the removed device can make
one from `K_e` that names only confirmed devices and still know the new key. Two honest rotators end
after one extra rotation. If only the counter moved, it tries again.

The removed device's renewal answers `device_removed`, as today. Its app SHOULD then delete its
vault keys, as housekeeping.

### 16.9 Devices that are behind

**Learning of it.** From `vault_key_epoch` in a pull, from `key_epoch_stale`, or from a list with a
higher epoch. The device runs §16.5 **before** it applies that page or calls that list forged.
(Built: a cycle that meets another number, higher or lower, ends there. It applies nothing of that
page and starts no recovery. The sync loop then asks for the account's key before its next cycle,
without an error. It asks at once, or at its next turn (up to 5 seconds later) if it had compared
the keys right before that cycle. It asks as well when the list it reads every 15 minutes is signed
with another key, and when a command has followed a change meanwhile. If the relay keeps naming
another number than the one it gives the key for, sync stops: with the sentence for a relay that
went back if the named number is lower, and otherwise with the one for a change that couldn't be
confirmed. "Keeps naming" means that it gave the same key twice in a row and named another number
after each. Failed requests and a change that was followed don't count.) The audio lane pauses on
`key_epoch_stale`, marks no upload as failed, and goes on after the adoption.
(Built: it takes key and number together from the saved sign-in, before each recording. A file
encrypted earlier under another key is encrypted again. One that the storage already has is not.)
The device verifies the current list under its key when the sync lanes start, before its first push,
**and when the relay no longer has the history it knows** (`relay_history.rs`), before the recovery
stages or sends anything (`start_recovery` and `resend_missing` in `outbox.rs`). If the list doesn't
verify, it stops as in §16.5. Otherwise a device on a lost key with the same epoch would send its
library again under that key. (Built: a recovery begins and ends only in a cycle that directly
follows a check of the key. In any other cycle it ends the cycle, and the loop checks at once. What
was written on this device since the relay went back can go up under the lost key before that: a
cycle sends first, and only the pull after it shows what the relay lost. Once the device has signed
in again, it sends that change once more under the account's key, so nothing is lost. But the first
copy stays, and every device without the lost key counts it as a change it can't read.)

That a device sends it again depends on §16.2: a sign-in in place needs the proof that the account's
keyring has the device's key, and signing out drops that key. A device that kept a key the keyring
doesn't have could open its own copy, would take it for delivered and never send it again, and the
other devices would miss the change. One way in lacks that proof: a signed-in device at epoch 0
without earlier keys gets the restore prompt (§16.12) and keeps its key if the user accepts. `hold`
(§16.2) covers that from step 7.

(Built for the start of the lanes: the sync loop asks `GET /account/keys` before its first cycle,
and the audio lane waits for it. Until that succeeds the loop neither pushes nor pulls. A pull could
move past changes that the device can't open yet, and the audio lane would seal under an old key. No
answer is asked for again as after a failed pull, or as late as a 429 with `Retry-After` says. Sync
stops only when the relay sent a list and the signature doesn't fit the key, the relay went back to
an earlier key, or a change is refused. An account without a saved list on its first key, a relay
without the route, and a list that is older or unreadable while the key fits are no reason to stop.
While sync is stopped, the loop asks again every minute and as soon as a command ends the stop.)

A **lower** epoch than the device's own, in a pull or in `key_epoch_stale`, is not a change to
follow. The relay was restored from before the change (below). A sign-in in place is another matter:
if another device repaired the relay and changed the key since, the new keyring proves this device's
key (§16.2), and the device goes on under a number that is the same as its own or lower. It keeps two
keys with one number, reads with both, and follows the next change from the new number.

**Saving the key.** The session gains the keyring as an optional field. The session file opens only
with the epoch recorded beside its sealing key, and the two are saved separately (A8, `sync.rs`).
So: write the keychain entry with the old `epoch` and an optional `next_epoch`, replace the file,
then write the entry with the new `epoch` alone. Loading tries both and records the one that opened
the file. A device fetches the keyring at every start of the sync lanes, which also restores what an
older app dropped.

**A key change during a fetch.** `save_list` compares a fetched list with the session as it is when
the list is saved. A list fetched before the device adopted a
new key would be refused as one with the wrong epoch, "Ask whoever runs the Relay". It is fetched
again instead, once.

**Unsent changes** are sealed when they are captured (`outbox.rs`). In every cycle, **before**
anything new is captured, the device tests each unacknowledged entry's data-key wrap with the
current key. It compares its `client_seq` counter with the relay's **first**,
and seals nothing again until the relay has answered: a library put back from a backup has a lower
counter, and its new numbers would be ones the relay already holds. One that doesn't open is:

- opened with any key it holds, sealed again with the current key under a **new** `client_seq`, and
  removed. One entry per transaction, through the write turnstile. Schema, engine and capability
  levels stay;
- or, if no key opens it, removed. The device decides this only after a **successful** `GET
  /account/keys` whose keyring opened. Until then nothing is pushed, and nothing pulled: a pull
  could move past changes that the device can't open yet. In the same
  transaction `relay_history::send_whole_library` is set, so the device reads the history once from
  the start and sends what the relay is missing. It MUST read the library in pieces.
  The rows are still in the database. The reseed path alone would not do: it walks only this
  device's own writes, and an entry can hold another device's rows after a relay restore.

The old `client_seq` can't be reused: the first push may have arrived with its answer lost, and
other bytes under that number are a `conflict`. If both copies arrive, the merge gives the same
result.

**Quarantined changes** are retried when a key is added. (Built: the engine does it in every cycle
whose keys are others than at the last try, before it pulls, so no caller has to.)

**A relay restored from before a rotation** has the old wraps, the old code and the removed device
again. The device stops and asks for the password **in place**. The app MUST NOT ask the user to
sign out there, because signing out deletes the only copy
of the newer keys. (Built: Sign out and Change Relay warn about it while sync is stopped. On a
device whose account changed its key they also warn until the relay has confirmed the device's key
since the app started.) After the prompt of §16.2 it holds the restored key and all its earlier ones, and
the key change, which the app offers at once with the removal, puts them all in the next keyring. It
then uploads the recordings it has on disk again (`audio::upload_everything_again`), because the
relay may have lost them. If a device that isn't updated holds up the key change, sync waits for it.

**If the user had already signed out,** the newer keys are gone from that device. It sends what it
has in readable form. What only exists sealed under a lost key stays unreadable until another device
that still holds the key signs in in place and changes the key.

### 16.10 Crashes and cases

| The rotator stops | What happens next |
|---|---|
| After sending the removal | The record and the current list say what is left (§16.8) |
| After the request, without an answer | It fetches `GET /account/keys` and adopts its own rotation as a receiver, through its **own envelope**, if the key is the one in `sent` (§16.8). The new key itself is never saved before the commit |
| Before the code is confirmed | `saved` is false on the relay, so every device offers a new one |

| Case | Result |
|---|---|
| Two devices rotate at once | The second gets `rotation_conflict`, forgets its key, adopts the winner's and rotates once more (§16.8). The recovery code the first one showed then stops working, and the second shows the new one |
| Rotation meets an approval, pairing, removal or decline | The first commit wins. The other gets a conflict or a deleted permission |
| An upload link issued before it | Works until it expires, 15 minutes by default. The keyring opens the recording |
| Waiting device | Signs in again and gets the new key from the wrap |
| Asleep for over 30 days | Its sign-in has expired (`REFRESH_TTL_SECS`), so it signs in again and gets the new key from the wrap and the old ones from the keyring. Unsent changes are kept and sealed again |
| Two rotations that share a number, after a restore one of them missed | The list doesn't verify under the other device's key, so it stops at its next list check. The password sign-in in place shows the restore prompt, unless the new keyring contains its key |

### 16.11 Capability gate, older apps and limits

**Level 2** means: this app does everything in §16.2, §16.3 (reading), §16.5 and §16.9. A build MUST
NOT claim it before. One exception: until step 7 it may stop where a signed-in device would accept
a restore, as §16.12 says under step 6. A restore accepted on a signed-out device has no `hold` yet
either. Two things raise the floor to 2: a rotation, and admitting a
phone, each in its own transaction (§16.6). `PUT /sync/capability` can do it too, once every device
seen in the last 30 days reports 2, so an app MUST NOT ask it for 2. So **alpha.14 and alpha.15 work as today until the account changes
its key or adds a phone.** A key change that fails leaves them working.

| alpha.14 and alpha.15 (level 1) | Result |
|---|---|
| Before that | No change, signing in included. A missing epoch means 0, which is right. Nobody is signed out |
| After it | Pull answers 426 "Update YapStack to keep syncing". Sign-in, notes and unsent changes stay. After a rotation a push gets `key_epoch_stale`, which these apps don't know and which leaves their unsent changes alone (`transport.rs` at both tags). A recording gets the same answer: they mark it as failed and try it again at the next start |
| Signing in after it | 426, before anything is changed. They say "This version of YapStack is too old for your account." (`syncErrors.ts` at both tags) |
| Approving, removing or pairing a device after it | 426 when they read the list, with the same sentence for Approve and Remove. Nothing is changed |
| Adding a phone themselves, before it | 426, and nothing is changed. Approve says "This version of YapStack is too old for your account." Pairing in alpha.15 doesn't know this answer there and says "Your Relay refused to add the device. Try again later." |
| alpha.15, paired by a newer app after it | It can't read or push until it updates |
| **Opened on a newer app's data** | Works from the same session. When it renews its sign-in or saves a list, it writes the session and the anchor without the fields it doesn't know: the keyring, `list_key` and the key-change record. The newer app fetches the keyring again, but a pending key change has to be started again with Change the key |
| **Opened on data from an interrupted key change** | If the app stopped between writing the session file and the keychain entry, the older app can't open the file and **shows signed out**. It deletes neither part (`load_session_wrapped`), and it can't sign in over them, because the relay answers 426 first (unless it was restored meanwhile). The newer app then opens the file with `next_epoch` |

**What rotation doesn't protect**

- Notes, recordings and keys already on the removed device, and old ciphertext anyone kept, together
  with the old key.
- Audio links it already had, for up to 15 minutes.
- **Changes sealed with the old key.** Devices keep accepting them, because the history is sealed
  with it. An honest relay refuses them from anyone. A removed device **working with a dishonest
  relay** can go on adding, changing and deleting notes on every device, and swapping recordings,
  without end. It can't read what is written after the rotation.
- **The password.** Rotation doesn't change it, and the new key is wrapped under it. Someone who
  knows the current password gets the new key by signing in, and the content too if the relay helps.
  A password changed before the rotation prevents that. Changed after, it doesn't take back a wrap
  they already have.
- Devices that haven't seen the new key (§16.2, §16.5).
- **Losing everything.** Getting the notes back takes a device or keyring with the key, or a
  readable copy on a device; a working sign-in, password or recovery code; and a relay that can be
  reached.
- A device the removed one added, if the user confirms it as theirs. One that isn't confirmed gets
  no new key (§16.8).

> **Old-key changes: accepted (KD10).** A signed last `changeset_seq` for the old key wouldn't close
> this, because the relay assigns those numbers. `client_seq` is different: the client chooses it
> and the changeset binds it (§5.2). So the keyring could hold, for each old key, the highest
> `client_seq` of every client, and devices with the new key could refuse anything above it. The
> rotate request would then also have to carry the rotator's pull position, so that the relay
> refuses a rotator that hasn't read everything. It wouldn't cover recordings. **A possible later
> improvement,** not designed here.

### 16.12 Tests, build order and references

As in §15.13, each claim has a test that fails when its guard is removed, and the pull request says
so.

| # | Claim | Test |
|---|---|---|
| KC1 | A list can't claim another epoch than its wrap | `K_e` holder and relay: old wrap with a list at `e + 50`, at sign-in and recovery. Swap v1 and v2, tenant and epoch |
| KC2 | An install with an anchor accepts another key only with a keyring that contains its own | At sign-in, recovery and pairing: an old key with a higher counter, a second key at the **same** epoch from a rotation the relay hid, and a key at a higher epoch. Anchors without `list_key`, signed in and signed out |
| KC3 | Only the listed device can open its envelope, and only with `K_from` | Wrong device, account, epoch, `psk`. Small-order, off-subgroup and all-zero keys |
| KC4 | A receiver adopts only a valid chain | Break each check of §16.5 alone. Nothing is saved. Network errors and a second rotation during the fetch are retried |
| KC5 | Only confirmed devices get the key | The removed device adds one, or changes a key, before the first attempt, before a retry, while the record is open and after a restore: the rotator stops and asks. A list that differs from the stored one: refused by the relay |
| KC6 | Rotation is all or nothing, with one winner | Fail each step of §16.6. Two rotators, both orders. A forged rotation to confirmed devices only: the rotator doesn't count it as its own |
| KC7 | Only an active device can delay the key change, and a failed one shuts nobody out | Remove the only level-1 device. A waiting level-1 device. After every failed rotation, alpha.15 still syncs |
| KC8 | A stop anywhere loses no key and no sign-in | Every row of the crash table, and between each write. A lost removal reply, then another device's rotation |
| KC9 | Unsent changes survive | One and three rotations, an answer lost before the first, a downgrade between, an oversized entry, a failed keyring fetch, and an entry no key opens that holds another device's rows. Nothing missing, and memory stays bounded on a large library |
| KC10 | Old content stays readable and isn't uploaded again | Existing and new device. Count uploaded bytes |
| KC11 | The audio lane waits for the key | Rotate during an upload. No entry is failed |
| KC12 | An old or foreign key can't get into a wrap | Password change with an old epoch, and from a device moved to a separate history. Sign-in and recovery racing a rotation |
| KC13 | The old code stops, the new one works | After a replacement and a rotation. Two replacements at once. A retry. A stolen token without the device key |
| KC14 | Password and code lost can be repaired | §16.7 on a paired device |
| KC15 | No phone beside an older app | Pairing, approval by alpha.15, recovery, signup. A level-1 pull racing the admission |
| KC16 | The upgrade signs nobody out | Sessions and anchors of alpha.14 and alpha.15 opened by the new app, and back, also after a stop between the two session writes |
| KC17 | Older apps lose nothing | The **released** alpha.14 and alpha.15 against the new relay, every row of §16.11, with Approve, Remove and pairing, with test accounts |
| KC18 | A restored relay is repaired in place, with every held key, and no recovery upload starts before that | Two devices, one signed out. Content sealed under the lost key opens on both afterwards. A pretended restore. A device that kept running with the lost key, at the same epoch as the new one, whose next pull finds the history changed: it stages and sends nothing for the recovery |

Also: vectors for both wraps, envelope, keyring, proofs and key conversion, one run of them without
`snow`; row-level security for the new table as the serving role; no key, code or envelope in a log;
the new routes in `read_access_flow.rs`; and a test that records the old-key limit of §16.11, in
place of the trust-model test of §15.13.

**Build order.** Each step is its own pull request. The relay deploys before the apps that need it.

1. Relay: the list route refuses epoch changes. Desktop: `list_key` in the anchor, `next_epoch`.
   (Built.)
2. Relay: `POST /auth/password/check`, the recovery-code routes, the reads under the lock,
   `recovery_code`. Migration 0020.
3. Desktop: the check before a password change, make a new recovery code, and the notice on other
   devices.
4. Shared crypto: wraps v2, envelope, keyring, proofs, conversion, vectors (§16.13). (Built.)
5. Relay: rotation, `GET /account/keys`, epoch and level checks, `wrapped_keyring` at sign-in,
   phones, `key_rotation`. Migration 0021. (Built. No app uses it yet.)
6. Engine and desktop: everything in level 2, claimed in the last commit. (Reading with earlier
   keys and sealing unsent changes again are built in the engine, and following a change in the
   shared sync client.) **Released before step 7.** Needs a test from a real saved anchor to the refusal of a list that brings back a removed
   device (§16.5), with the removed devices of every anchor for the address and email, forgotten
   ones included.
   **Not in this step:** accepting a restore on a signed-in device. The prompt, the record with
   `hold` and the key change that ends it come together in step 7. Until then the password sign-in
   in place goes on if the key is the one the device has, or if the new keyring proves the
   device's key (§16.2). Otherwise, and when the relay's epoch is lower than the device's (§16.9),
   sync stops, keeps every key, sends nothing and says that this computer needs a newer YapStack.
   It also stops there if the list brings back a removed device (§7.4). Only an older or different
   list under a key that is the device's own or proven gets the prompt of §7.4 (§16.2).
   This covers only a device that is still signed in. On a signed-out one the restore prompt of
   §7.4 stays as it is: signing out has already deleted that device's keys. It also stays on a
   signed-in device at epoch 0 that holds no earlier key, and only there: it has no newer key to
   lose.
   **Level 2 may be claimed only when these end-to-end scenarios pass** (`key_change.rs` of
   `sync_e2e`): `key-change-online`, `-offline`,
   `-lost-answer`, `-recording`, `-list-fetch`, `-waiting-device`, `-turning-on`,
   `-removed-device`, `-killed`, `-relay-restored`, `-pairing` and `-paired-after`.
   (Built: all pass.)
   An app that follows the key must also send its number with every upload (§16.6). Otherwise the
   relay takes it for 0 and refuses every push with `key_epoch_stale`, sealed again or not. The
   number comes from the key the content is sealed under, never from elsewhere: the relay can't
   check it, and would keep content that an earlier key opens. (Built in the engine.)
   `-paired-after` MUST cover a computer that signed out before the change and is paired after it.
7. Desktop: Remove rotates, and Change the key. Before any app can change a key, `hold` (§16.2,
   §16.8) MUST also cover accepting a restore on a signed-out device: after step 6 alone it goes on
   under the earlier key, which a removed device may know.
   The restore prompt of §16.2 MUST also appear when the relay's key has the same number as the
   device's or a higher one, and the new keyring lacks the device's key. Step 6 tells such a device
   to update, and the prompt is its only way out. Tested with a device that step 6 stopped after a
   restore and another key change: after the update it accepts, changes the key and syncs again,
   and loses nothing.
   When pairing stops because another key isn't proven, it still says "Make a new code", which doesn't
   help. With the prompt it MUST point to the password sign-in instead. The sentences that end in
   "Nothing was changed" MUST change with it: at pairing that is true only on this computer, because
   the other one has already added it to the list.
   The prompt MUST also appear on a signed-in device when the list brings back a device this one saw
   removed. It names that device and needs the separate confirmation of §7.4; nothing accepts it
   automatically. A removed computer that is approved again keeps its key, so a device that slept
   through that and a key change gets here honestly. Step 6 only stops it: it keeps its keys and
   sends nothing.
   **Open, to decide in this step:** whether the prompt also appears when the new keyring is missing
   or doesn't open. §16.2 reads that way, because the proof is missing there too. Step 6 says that
   the earlier keys can't be opened and to ask whoever runs the relay.
   **Also open:** whether `hold` must cover accepting an older or different list under the same key
   (§16.2) too.
   **First, someone checks §16.4 against Thormarker's paper**: that it covers this construction,
   and that its result carries over to `Npsk0`.

The iPhone app joins after step 7, at level 2 from its first version.

**References.** T. Perrin, *The Noise Protocol Framework*, revision 34: §7.4 (one-way patterns), §9
(psk), §14 (key reuse). E. Thormarker, *On using the same key pair for Ed25519 and an X25519 based
KEM*, IACR ePrint 2021/509. RFC 7748, RFC 8032, RFC 5869.

### 16.13 Test vectors

> Generated on 2026-12-29 by a throwaway Python program outside this repository, written from this
> section: libsodium (PyNaCl 1.6.2) for XChaCha20-Poly1305, Ed25519, X25519 and the key conversion,
> and Python's own HMAC and SHA-2. The envelopes were made twice, from the Noise specification
> without a Noise library and with `noiseprotocol` 0.3.1, with the same bytes. Neither uses `snow`.
> `crates/yapstack-crypto` makes the same bytes, and one of its tests opens the envelopes without
> `snow` too. Random values are fixed here only to make the output repeatable. `40..5f` counts up by
> one from `40`.

```
--- inputs ---
tenant_id, epochs     = 11..11 (16 bytes), from_epoch 1, to_epoch 2
K_from, K_to          = 40..5f, 80..9f
master_key            = 00..1f, with nonce a0..b7
recovery_key          = 20..3f, with nonce b0..c7
keyring entries       = (0, 60..7f), (1, K_from), with nonce c0..d7
device A              = client_id 22..22, seed e8..ff00..07, envelope e_priv 10..2f
device B, the rotator = client_id 33..33, seed 50..6f, envelope e_priv 30..4f
signature             = d0..ff00..0f (64 bytes)
recovery_auth_key     = 44..44 (32 bytes)
--- wraps of K_to at epoch 2 ---
wrapped_password      = 019c8eee103136a4b456afa4e32e4c193d59551aeaba45200825692f0a3ef1d632a0a1a2
                        a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b78e71087a4a3220699138f192e7eb22
                        819dc4286b65e1f94e908e65bf17b26cd53619e83c4df9efde69b70345cbc4943b
wrapped_recovery      = 0143565da5ebe2270183bbf01c7a1a043e7d02499f1754aa06bccf5b6931baf061b0b1b2
                        b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c765e4c44e66b685e61346229041d3e4
                        b78cbc0eb4242d6693b379216f802f8fa4140c853cf413174c872cbbd9ee6013f7
--- wraps of K_from at epoch 0, with the same keys and nonces (v1, §4.2) ---
wrapped_password      = 019c8eee103136a4b456afa4e32e4c193d59551aeaba45200825692f0a3ef1d632a0a1a2
                        a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b74eb1c8ba8af2e0a951f83152272be2
                        415d04e8aba521398e504ea57fd772ac15c727520ef17307da2d30e46aa489cbc2
wrapped_recovery      = 0143565da5ebe2270183bbf01c7a1a043e7d02499f1754aa06bccf5b6931baf061b0b1b2
                        b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c7a524048ea6764526d386e250811324
                        774c7cce74e4eda65373b9e1af40ef4f64164365a119d9703700f65f3b3f68b222
--- keyring ---
wrapped_keyring       = 01eef5620f925fca8071d59da3ba98ce1864f5fe09d4859ee306373bd51cee45f2c0c1c2
                        c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7af284a0675736c831e5f91794282e2
                        4c3d0b218498683d73473f3563469d95fac35964203f7edc114e1e61dab4ae4b4df79f0a
                        ce11139346827717d2a959a415d352c5a87fdd8d037f2c0cbd67747bf7245035d1ea4f26
                        ba
--- key conversion ---
A ed25519_pub         = de8f149f39bde3c99971dc6141dda6afc1a185de14af7c52f702ff5aaaf51ae8
A x_pub               = 1273951d9b85ad183f741f27ec429a1cb51ecd48da2855ef555e602414135548
A x_priv              = c81aec9b009e8aa2275951d58dad3b43320f0cce9977bd5cbc6fe9178a84357c
B ed25519_pub         = 3f7708d5f5cc2bc633b59d2b3a2ed92e7479220c6f08ade208bebcd8580ab93b
B x_pub               = 1084f97dcc3125bdd2c3ccbe57dc872fe246539a43565830f47e6e78257b3a72
B x_priv              = e84011319a84fe89c458c91bde3e134baa94041ef7c517860fd6e78cc6a1dc68
--- envelopes ---
psk                   = e915ca37484b64a2948b15cf7c8e8c865c38ef1a2cfbbff740e36434cfd286ac
A prologue            = 0000001b796170737461636b2e726f746174652e656e76656c6f70652e76310000001011
                        111111111111111111111111111111000000040000000100000004000000020000001022
                        22222222222222222222222222222200000020de8f149f39bde3c99971dc6141dda6afc1
                        a185de14af7c52f702ff5aaaf51ae8
A envelope            = d89e3bad79437dbed9f843418304f460ff05c7fe81fe4a9577a804cb9367ff66da8a0b2c
                        a183d89ddbb5dc7c469a97eb5a0b486bb1ceb57b31ce33c2c2e291d97efd037b3afe279b
                        9d4b6ea820517903
B envelope            = 34e42d4af5ef94a07a3a84201b889d4cd1a743cb27b11b6a10438a8feb8e58478354278e
                        df0b518dd3db3dbd9359ac5485a4fc4dde2d99f40d3bad4262a1ec750ca2b0789c62116a
                        35b682443e5f53c9
--- proof by B, over the wraps at epoch 2, the keyring and both envelopes ---
SHA-256(message)      = ff9632e3016f06a50df0ffb7bd7dcf00115c27daefb871ba8a10fae5cae45345
proof                 = 935fb7c7c1cdbb8909b9a82285d396ddcd8bc2b612970ecaf2028070f200e9a77f6df05b
                        22728ecc06da925fc235014ccba8347da874dc8a605d19917c186306
```

The vector for the proof of §16.7 is in `crates/yapstack-crypto/src/recovery.rs`.
