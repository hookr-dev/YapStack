// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing code (CRYPTO_SPEC §15.3).

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use zeroize::Zeroizing;

use super::address::RelayAddress;
use super::wire::{lp_secret, Reader};
use super::PairError;
use crate::aead::lp;

pub(super) const CODE_VERSION: u8 = 0x01;
const TEXT_FAMILY: &str = "YAPSTACK-PAIR-";
const TEXT_PREFIX: &str = "YAPSTACK-PAIR-1.";
const MAX_URL_BYTES: usize = 255;
/// Five length prefixes, then version, address, session id, public key and secret.
const MAX_CODE_BYTES: usize = 5 * 4 + 1 + MAX_URL_BYTES + 16 + 32 + 32;
const PROLOGUE_DOMAIN: &[u8] = b"yapstack.pair.prologue.v1";

/// The bytes behind the QR code and the pasted link. Holds a one-time secret, so it has no
/// `Debug` and erases the secret on drop.
pub struct PairingCode {
    relay: RelayAddress,
    session_id: [u8; 16],
    pub(super) trusted_public: [u8; 32],
    pub(super) secret: Zeroizing<[u8; 32]>,
}

impl PairingCode {
    pub(super) fn new(
        relay: RelayAddress,
        session_id: [u8; 16],
        trusted_public: [u8; 32],
        secret: Zeroizing<[u8; 32]>,
    ) -> Self {
        Self {
            relay,
            session_id,
            trusted_public,
            secret,
        }
    }

    /// Read a code exactly as [`Self::to_text`] wrote it. Surrounding spaces are refused;
    /// a paste box should trim first.
    ///
    /// # Errors
    /// [`PairError::UnsupportedVersion`] for a code from a newer app, otherwise
    /// [`PairError::MalformedCode`].
    pub fn parse(text: &str) -> Result<Self, PairError> {
        let Some(encoded) = text.strip_prefix(TEXT_PREFIX) else {
            return Err(if text.starts_with(TEXT_FAMILY) {
                PairError::UnsupportedVersion
            } else {
                PairError::MalformedCode
            });
        };
        if encoded.len() > MAX_CODE_BYTES.div_ceil(3) * 4 {
            return Err(PairError::MalformedCode);
        }
        let mut bytes = Zeroizing::new(vec![0u8; MAX_CODE_BYTES + 3]);
        let len = URL_SAFE_NO_PAD
            .decode_slice(encoded, &mut bytes)
            .map_err(|_| PairError::MalformedCode)?;
        Self::from_bytes(&bytes[..len])
    }

    fn from_bytes(bytes: &[u8]) -> Result<Self, PairError> {
        let mut r = Reader::new(bytes);
        match r.array::<1>() {
            Some([CODE_VERSION]) => {}
            Some(_) => return Err(PairError::UnsupportedVersion),
            None => return Err(PairError::MalformedCode),
        }
        let code = (|| {
            let code = Self {
                relay: RelayAddress::from_code(r.text(MAX_URL_BYTES)?)?,
                session_id: r.array()?,
                trusted_public: r.array()?,
                secret: r.secret()?,
            };
            r.at_end().then_some(code)
        })();
        code.ok_or(PairError::MalformedCode)
    }

    /// The text for the QR code or the clipboard.
    #[must_use]
    pub fn to_text(&self) -> Zeroizing<String> {
        let bytes = lp_secret(&[
            &[CODE_VERSION],
            self.relay.as_str().as_bytes(),
            &self.session_id,
            &self.trusted_public,
            self.secret.as_slice(),
        ]);
        // Full capacity up front, so the string never moves and leaves a copy behind.
        let mut text = Zeroizing::new(String::with_capacity(
            TEXT_PREFIX.len() + bytes.len().div_ceil(3) * 4,
        ));
        text.push_str(TEXT_PREFIX);
        URL_SAFE_NO_PAD.encode_string(&bytes, &mut text);
        text
    }

    /// The relay. N shows its host and connects only after the user accepts it.
    #[must_use]
    pub fn relay(&self) -> &RelayAddress {
        &self.relay
    }

    /// The mailbox id. N must refuse one it has used before (§15.4).
    #[must_use]
    pub fn session_id(&self) -> &[u8; 16] {
        &self.session_id
    }

    pub(super) fn prologue(&self) -> Vec<u8> {
        lp(&[
            PROLOGUE_DOMAIN,
            &[CODE_VERSION],
            self.relay.as_str().as_bytes(),
            &self.session_id,
        ])
    }
}
