-- SPDX-License-Identifier: AGPL-3.0-only
-- Declining a join request (CRYPTO_SPEC §15.10).
--
-- An active device may decline a waiting one. Its row becomes `revoked`, like a removed
-- device's, and `declined_at` says why. Older apps treat any status they don't know as
-- approved, so there is no new status.
--
-- Additive: a relay from before this migration never writes the column.
-- (0015 belongs to the audio replacement migration.)
ALTER TABLE devices ADD COLUMN declined_at timestamptz;

-- `PUT /devices/roster` refuses to approve a row with `declined_at`. Left on an approved
-- device it would block every later approval, so it can only exist on a `revoked` row.
ALTER TABLE devices
    ADD CONSTRAINT devices_declined_only_when_revoked
    CHECK (declined_at IS NULL OR status = 'revoked');

-- Any statement that moves a row out of `revoked` clears it: asking again, recovery, and
-- whatever is added later. Done here so that no such statement can forget it, including
-- those of an older relay started again after a decline.
CREATE FUNCTION yapstack_clear_declined() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    NEW.declined_at := NULL;
    RETURN NEW;
END;
$$;
CREATE TRIGGER devices_clear_declined
    BEFORE UPDATE ON devices
    FOR EACH ROW
    WHEN (OLD.status = 'revoked' AND NEW.status <> 'revoked')
    EXECUTE FUNCTION yapstack_clear_declined();
