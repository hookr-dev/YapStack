-- SPDX-License-Identifier: AGPL-3.0-only
-- Device pairing (CRYPTO_SPEC §15.8): the enrolment permission, one row per pairing session,
-- and the time a device was removed.
--
-- A row is `open` once an approved device (T) starts a session, for that device's sign-in
-- (`owner_family`). The roster upload that adds the new device (N) turns it `enrolled` and
-- stores the handshake hash that T's proof covers. N's one sign-in with its device key uses it
-- up. A row counts for 10 minutes from when it reached its state; expired rows are deleted
-- whenever a row of the same account is made or used, and by `yapstack_sweep_pair_permissions`.
-- The session id is kept here, as §15.12 allows, and never in a log.
CREATE TABLE pair_permissions (
    session_id        bytea PRIMARY KEY CHECK (length(session_id) = 16),
    workspace_id      uuid NOT NULL REFERENCES workspaces(id),
    opener_client_id  uuid NOT NULL,
    owner_family      uuid NOT NULL,
    state             text NOT NULL CHECK (state IN ('open', 'enrolled')),
    paired_client_id  uuid,
    handshake_hash    bytea CHECK (length(handshake_hash) = 32),
    opened_at         timestamptz NOT NULL DEFAULT now(),
    enrolled_at       timestamptz,
    CHECK ((state = 'enrolled') = (paired_client_id IS NOT NULL)),
    CHECK ((state = 'enrolled') = (handshake_hash IS NOT NULL)),
    CHECK ((state = 'enrolled') = (enrolled_at IS NOT NULL))
);
CREATE INDEX pair_permissions_workspace_idx ON pair_permissions (workspace_id);
SELECT yapstack_apply_rls('pair_permissions');

-- A permission opened before a device was removed can't make it active again (§15.8).
ALTER TABLE devices ADD COLUMN removed_at timestamptz;

-- The hourly sweep runs without an account, so row-level security would hide every row. It
-- deletes only rows that no longer count, and returns how many.
CREATE OR REPLACE FUNCTION yapstack_sweep_pair_permissions()
RETURNS bigint
LANGUAGE sql
VOLATILE
SECURITY DEFINER
SET row_security = off
SET search_path = pg_catalog, public
AS $$
    WITH gone AS (
        DELETE FROM pair_permissions
        WHERE coalesce(enrolled_at, opened_at) < now() - interval '10 minutes'
        RETURNING 1
    )
    SELECT count(*) FROM gone
$$;

REVOKE ALL ON FUNCTION yapstack_sweep_pair_permissions() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION yapstack_sweep_pair_permissions() TO yapstack_app;
