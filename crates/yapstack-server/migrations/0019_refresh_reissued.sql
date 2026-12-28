-- SPDX-License-Identifier: AGPL-3.0-only
-- A renewal whose reply was lost can be asked for again (SYNC_SPEC §5.8, CRYPTO_SPEC A12).
--
-- Set on a refresh token that was handed out a second time. Two holders may have it then, so
-- its own renewal can't be asked for again: the second one to renew ends the sign-in.
--
-- Additive: a relay from before this migration never reads or writes the column.
ALTER TABLE refresh_tokens ADD COLUMN reissued boolean NOT NULL DEFAULT false;
