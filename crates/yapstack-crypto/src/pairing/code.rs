// SPDX-License-Identifier: AGPL-3.0-only
//! The pairing code (CRYPTO_SPEC §15.3).

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use zeroize::Zeroizing;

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
    relay_url: String,
    session_id: [u8; 16],
    pub(super) trusted_public: [u8; 32],
    pub(super) secret: Zeroizing<[u8; 32]>,
}

impl PairingCode {
    pub(super) fn new(
        relay_url: &str,
        session_id: [u8; 16],
        trusted_public: [u8; 32],
        secret: Zeroizing<[u8; 32]>,
    ) -> Result<Self, PairError> {
        if !is_relay_url(relay_url) {
            return Err(PairError::InvalidInput);
        }
        Ok(Self {
            relay_url: relay_url.to_owned(),
            session_id,
            trusted_public,
            secret,
        })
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
            let relay_url = r.text(MAX_URL_BYTES).filter(|u| is_relay_url(u))?;
            let code = Self {
                relay_url: relay_url.to_owned(),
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
            self.relay_url.as_bytes(),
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

    /// The relay address. N shows its host name and connects only after the user accepts it.
    #[must_use]
    pub fn relay_url(&self) -> &str {
        &self.relay_url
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
            self.relay_url.as_bytes(),
            &self.session_id,
        ])
    }
}

/// The shape the client's own address normaliser produces. Whether the address may be used
/// at all (a loopback host, for example) is the app's decision.
fn is_relay_url(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    url.len() <= MAX_URL_BYTES
        && url.bytes().all(|b| b.is_ascii_graphic())
        && !url.ends_with('/')
        && host.is_some_and(|h| !h.is_empty() && !h.starts_with('/'))
}
