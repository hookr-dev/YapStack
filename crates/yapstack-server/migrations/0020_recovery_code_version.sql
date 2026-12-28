-- SPDX-License-Identifier: AGPL-3.0-only
-- Replacing the recovery code (CRYPTO_SPEC §16.7, amendment A14).
--
-- `PUT /auth/recovery-code` replaces an account's recovery wrap, salt and verifier together
-- and raises `recovery_version` by 1, so of two devices replacing it at once one is refused.
-- Version 0 is the code from sign-up. The last two columns let the other devices say when the
-- code was changed and on which device; both are NULL for version 0. `recovery_saved` is false
-- only while a code made by a vault-key rotation hasn't been confirmed. Nothing sets it to
-- false yet.
--
-- Additive: a relay from before this migration never reads or writes these columns.
-- (0019 belongs to another change.)
ALTER TABLE users
    ADD COLUMN recovery_version    bigint  NOT NULL DEFAULT 0,
    ADD COLUMN recovery_saved      boolean NOT NULL DEFAULT true,
    ADD COLUMN recovery_changed_at timestamptz,
    ADD COLUMN recovery_changed_by uuid;
