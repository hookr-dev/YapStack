// SPDX-License-Identifier: AGPL-3.0-only
//! The fingerprint of a device's key (CRYPTO_SPEC §7.5 step 5, §12).

use std::fmt;
use std::str::FromStr;

use data_encoding::BASE32_NOPAD;
use sha2::{Digest, Sha256};

use crate::CryptoError;

/// The first 10 bytes of SHA-256 over a device's raw Ed25519 public key.
///
/// As text it is 16 characters of upper-case base32 without groups, the form the app saves. The
/// screen shows it in groups of four. Text in any other form doesn't parse, so it can't become a
/// fingerprint that matches no device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DeviceFingerprint([u8; 10]);

impl DeviceFingerprint {
    #[must_use]
    pub fn of(ed25519_pub: &[u8; 32]) -> Self {
        let mut first = [0; 10];
        first.copy_from_slice(&Sha256::digest(ed25519_pub)[..10]);
        Self(first)
    }
}

impl fmt::Display for DeviceFingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&BASE32_NOPAD.encode(&self.0))
    }
}

impl FromStr for DeviceFingerprint {
    type Err = CryptoError;

    fn from_str(text: &str) -> Result<Self, CryptoError> {
        BASE32_NOPAD
            .decode(text.as_bytes())
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .map(Self)
            .ok_or(CryptoError::Malformed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_saved_form_parses() {
        // From outside this crate: Python's hashlib and base64, over 32 zero bytes.
        let text = "MZUHVLPYMK6XO3EP";
        let fingerprint = DeviceFingerprint::of(&[0; 32]);
        assert_eq!(fingerprint.to_string(), text);
        assert_eq!(text.parse::<DeviceFingerprint>().unwrap(), fingerprint);
        let grouped = format!(
            "{} {} {} {}",
            &text[..4],
            &text[4..8],
            &text[8..12],
            &text[12..]
        );
        for wrong in [
            String::new(),
            grouped.replace(' ', "-"),
            grouped,
            text.to_lowercase(),
            format!("{text}\n"),
            format!(" {text}"),
            format!("{text}AA"),
            text[..15].to_owned(),
            "A".repeat(52),
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_owned(),
        ] {
            assert!(wrong.parse::<DeviceFingerprint>().is_err(), "{wrong:?}");
        }
    }
}
