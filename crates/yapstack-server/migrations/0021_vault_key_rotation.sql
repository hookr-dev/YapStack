-- SPDX-License-Identifier: AGPL-3.0-only
-- Vault-key rotation (CRYPTO_SPEC §16, amendment A13).
--
-- `wrapped_keyring` holds the account's earlier vault keys, sealed under the current one. It is
-- NULL until the first rotation, at epoch 0. `vault_key_envelopes` holds each new key, sealed to
-- one device that stays: the row (to_epoch, client_id) takes that device from `from_epoch` to
-- `to_epoch`. Earlier rotations' rows stay, so a device that missed several can follow them all.
-- The relay can open none of this.
--
-- Additive: a relay from before this migration never reads or writes these.
ALTER TABLE device_roster ADD COLUMN wrapped_keyring bytea;

CREATE TABLE vault_key_envelopes (
    workspace_id  uuid   NOT NULL REFERENCES workspaces(id),
    to_epoch      bigint NOT NULL,
    client_id     uuid   NOT NULL,
    from_epoch    bigint NOT NULL,
    envelope      bytea  NOT NULL CHECK (length(envelope) = 80),
    PRIMARY KEY (workspace_id, to_epoch, client_id)
);
SELECT yapstack_apply_rls('vault_key_envelopes');
