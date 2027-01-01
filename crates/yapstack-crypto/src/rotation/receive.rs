// SPDX-License-Identifier: AGPL-3.0-only
//! What a device checks before it takes a new vault key (CRYPTO_SPEC §16.5).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use ed25519_dalek::SigningKey;

use super::{check_list_signature, next_epoch, open_envelope, Key, Keyring, RotationError};
use crate::fingerprint::DeviceFingerprint;
use crate::roster::SignedRoster;

/// One of this device's envelopes from `GET /account/keys`. Has no `Debug`: it holds the
/// envelope.
#[derive(Clone, Copy)]
pub struct ReceivedEnvelope<'a> {
    pub from_epoch: u32,
    pub to_epoch: u32,
    pub envelope: &'a [u8],
}

/// The answer of `GET /account/keys` (§16.6). Has no `Debug`: it holds envelopes.
#[derive(Clone, Copy)]
pub struct AccountKeys<'a> {
    pub vault_key_epoch: u32,
    pub list: &'a SignedRoster,
    pub list_signature: &'a [u8; 64],
    pub wrapped_keyring: &'a [u8],
    pub envelopes: &'a [ReceivedEnvelope<'a>],
}

/// This device and what it holds now. Has no `Debug`: it holds keys.
#[derive(Clone, Copy)]
pub struct Receiver<'a> {
    pub tenant_id: &'a [u8; 16],
    pub client_id: &'a [u8; 16],
    pub device_seed: &'a [u8; 32],
    pub epoch: u32,
    pub vault_key: &'a [u8; 32],
    pub keyring: &'a Keyring,
    /// Of the last list it saved.
    pub list_counter: u64,
    /// Every device it saw removed (§7.4). Its own key may be among them: that one coming back is
    /// no reason to stop.
    pub removed_devices: &'a [DeviceFingerprint],
}

/// What to save, all of it or nothing. Has no `Debug`: it holds keys.
pub struct Adopted {
    pub epoch: u32,
    pub vault_key: Key,
    /// Every earlier key: the relay's, and those this device had.
    pub keyring: Keyring,
}

impl Receiver<'_> {
    /// Every check of §16.5.
    ///
    /// Only for a device that is behind: without an envelope there is nothing to adopt, and that
    /// is an error too.
    ///
    /// # Errors
    /// The check that failed. The device then keeps what it has, and stops.
    pub fn adopt(&self, served: &AccountKeys<'_>) -> Result<Adopted, RotationError> {
        let mut earlier = Keyring::new();
        let mut epoch = self.epoch;
        let mut vault_key = Key::new(*self.vault_key);
        for e in served.envelopes {
            if e.from_epoch != epoch || e.to_epoch != next_epoch(epoch)? {
                return Err(RotationError::Chain);
            }
            let next = open_envelope(
                self.tenant_id,
                epoch,
                &vault_key,
                self.client_id,
                self.device_seed,
                e.envelope,
            )?;
            earlier.add(epoch, &vault_key);
            epoch = e.to_epoch;
            vault_key = next;
        }
        if served.envelopes.is_empty() || epoch != served.vault_key_epoch {
            return Err(RotationError::Chain);
        }

        self.check_list(served.list, served.list_signature, epoch, &vault_key)?;

        let mut keyring = Keyring::open(&vault_key, served.wrapped_keyring, self.tenant_id, epoch)?;
        if !earlier
            .newest_first()
            .all(|(epoch, key)| keyring.contains(epoch, key))
        {
            return Err(RotationError::KeyringIncomplete);
        }
        keyring.add_all(self.keyring);
        Ok(Adopted {
            epoch,
            vault_key,
            keyring,
        })
    }

    /// Check 3 of §16.5 for a newer list under the key this device holds already.
    ///
    /// # Errors
    /// The check that failed.
    pub fn check_list_under_same_key(
        &self,
        list: &SignedRoster,
        signature: &[u8; 64],
    ) -> Result<(), RotationError> {
        self.check_list(list, signature, self.epoch, self.vault_key)
    }

    fn check_list(
        &self,
        list: &SignedRoster,
        signature: &[u8; 64],
        epoch: u32,
        vault_key: &[u8; 32],
    ) -> Result<(), RotationError> {
        check_list_signature(vault_key, list, signature)?;
        if list.vault_key_epoch != epoch {
            return Err(RotationError::ListEpoch);
        }
        if list.tenant_id.as_bytes() != self.tenant_id {
            return Err(RotationError::ListAccount);
        }
        let own_key = B64.encode(SigningKey::from_bytes(self.device_seed).verifying_key());
        if !list
            .devices
            .iter()
            .any(|d| d.client_id.as_bytes() == self.client_id && d.ed25519_pub == own_key)
        {
            return Err(RotationError::NotListed);
        }
        if list.counter <= self.list_counter {
            return Err(RotationError::ListCounter);
        }
        for device in list.devices.iter().filter(|d| d.ed25519_pub != own_key) {
            let key: [u8; 32] = B64
                .decode(&device.ed25519_pub)
                .ok()
                .and_then(|key| key.try_into().ok())
                .ok_or(RotationError::Malformed)?;
            if self.removed_devices.contains(&DeviceFingerprint::of(&key)) {
                return Err(RotationError::BringsBackRemoved);
            }
        }
        Ok(())
    }
}
