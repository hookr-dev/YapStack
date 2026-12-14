-- SPDX-License-Identifier: AGPL-3.0-only
-- YapStack relay — keep serving a part's recording until its replacement has arrived.
--
-- `ciphertext_sha256` stays what `GET /audio/part/{id}` serves. A later upload for the same
-- part waits in `pending_sha256` until the relay sees its object in storage, then takes over
-- (audio.rs). Both count towards `audio_blobs.refcount`.
--
-- Additive: two nullable columns with no default (no table rewrite). Existing rows have
-- nothing pending and keep serving what they serve now.

ALTER TABLE audio_objects ADD COLUMN pending_sha256 bytea;
ALTER TABLE audio_objects ADD COLUMN pending_at timestamptz;

-- The daily sweep's lookup; almost always empty.
CREATE INDEX audio_objects_pending_idx
    ON audio_objects (workspace_id)
    WHERE pending_sha256 IS NOT NULL;
