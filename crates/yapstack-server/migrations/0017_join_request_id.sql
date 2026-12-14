-- SPDX-License-Identifier: AGPL-3.0-only
-- Which request to join a decline is about (CRYPTO_SPEC §15.10).
--
-- A declined device can ask again. A decline of the first request that arrives late must not
-- turn down the second one, so each request has an id, and a decline names it.
--
-- The default also gives every existing row an id of its own. Additive: a relay from before
-- this migration never reads or writes the column.
ALTER TABLE devices ADD COLUMN request_id uuid NOT NULL DEFAULT gen_random_uuid();

-- A device that starts waiting again makes a new request, whichever statement does it. One
-- that signs in again while it is already waiting keeps its request: with a new id each time
-- it could never be declined.
CREATE FUNCTION yapstack_new_join_request() RETURNS trigger
    LANGUAGE plpgsql AS $$
BEGIN
    NEW.request_id := gen_random_uuid();
    RETURN NEW;
END;
$$;
CREATE TRIGGER devices_new_join_request
    BEFORE UPDATE ON devices
    FOR EACH ROW
    WHEN (OLD.status <> 'pending' AND NEW.status = 'pending')
    EXECUTE FUNCTION yapstack_new_join_request();
