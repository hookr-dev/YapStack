// SPDX-License-Identifier: AGPL-3.0-only
//! The signed device list (CRYPTO_SPEC §7.3) and its canonical bytes, shared by the app, which
//! signs and verifies them, and the relay, which can't verify the signature but checks a digest
//! of them (§15.8).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// One device in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RosterDeviceEntry {
    pub client_id: Uuid,
    /// base64 of the device's 32-byte Ed25519 public key.
    pub ed25519_pub: String,
    pub label: String,
    pub added_at: String,
}

/// The device list as it is signed, and as the relay stores it, in JSON.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedRoster {
    pub version: u8,
    pub tenant_id: Uuid,
    pub vault_key_epoch: u32,
    pub counter: u64,
    pub devices: Vec<RosterDeviceEntry>,
}

/// Canonical roster bytes (§7.3): `LP(§5)` over version, tenant_id, vault_key_epoch(u32be),
/// counter(u64be), device count(u32be), then each device's {client_id, ed25519_pub(raw),
/// label, added_at}. Deterministic and unambiguous (LP), so the signer and any verifier
/// reconstructing the roster from its stored JSON produce identical bytes.
///
/// # Errors
/// A message if a public key isn't base64, or the list is too long to count.
pub fn canonical_bytes(r: &SignedRoster) -> Result<Vec<u8>, String> {
    let mut owned: Vec<Vec<u8>> = Vec::with_capacity(5 + r.devices.len() * 4);
    owned.push(vec![r.version]);
    owned.push(r.tenant_id.as_bytes().to_vec());
    owned.push(r.vault_key_epoch.to_be_bytes().to_vec());
    owned.push(r.counter.to_be_bytes().to_vec());
    owned.push(
        u32::try_from(r.devices.len())
            .map_err(|_| "roster too large".to_string())?
            .to_be_bytes()
            .to_vec(),
    );
    for d in &r.devices {
        owned.push(d.client_id.as_bytes().to_vec());
        let pk = B64
            .decode(d.ed25519_pub.as_bytes())
            .map_err(|_| "roster: invalid ed25519_pub base64".to_string())?;
        owned.push(pk);
        owned.push(d.label.as_bytes().to_vec());
        owned.push(d.added_at.as_bytes().to_vec());
    }
    let refs: Vec<&[u8]> = owned.iter().map(Vec::as_slice).collect();
    Ok(crate::aead::lp(&refs))
}

/// SHA-256 of [`canonical_bytes`]: `roster_digest` in an enrolment (§15.8).
///
/// # Errors
/// As [`canonical_bytes`].
pub fn digest(r: &SignedRoster) -> Result<[u8; 32], String> {
    Ok(Sha256::digest(canonical_bytes(r)?).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Vector {
        name: &'static str,
        json: &'static str,
        canonical: &'static str,
        sha256: &'static str,
    }

    /// Made by the app's own encoder in `apps/desktop/src-tauri/src/sync.rs` as it was before
    /// this module, from these lists. The first is the one a signup makes: counter 0, epoch 0
    /// and the all-zero tenant (§7.5).
    const VECTORS: &[Vector] = &[
    Vector {
        name: "signup",
        json: r#"{"counter":0,"devices":[{"added_at":"2026-12-01T09:30:00.123456+00:00","client_id":"6f1c2a4e-8b3d-4c5e-9f70-1a2b3c4d5e6f","ed25519_pub":"ERERERERERERERERERERERERERERERERERERERERERE=","label":"Studio Mac"}],"tenant_id":"00000000-0000-0000-0000-000000000000","vault_key_epoch":0,"version":1}"#,
        canonical: "0000000101000000100000000000000000000000000000000000000004000000000000000800000000000000000000000400000001000000106f1c2a4e8b3d4c5e9f701a2b3c4d5e6f0000002011111111111111111111111111111111111111111111111111111111111111110000000a53747564696f204d616300000020323032362d31322d30315430393a33303a30302e3132333435362b30303a3030",
        sha256: "71612b890e8b09c14577982012a1d16192f25a26d611a5d6f4dce59471e54590",
    },
    Vector {
        name: "paired",
        json: r#"{"counter":7,"devices":[{"added_at":"2026-12-01T09:30:00.123456+00:00","client_id":"6f1c2a4e-8b3d-4c5e-9f70-1a2b3c4d5e6f","ed25519_pub":"ERERERERERERERERERERERERERERERERERERERERERE=","label":"Studio Mac"},{"added_at":"2026-12-13T18:05:42+01:00","client_id":"a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d","ed25519_pub":"IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=","label":"Büro-PC ✓"},{"added_at":"","client_id":"00000000-0000-4000-8000-000000000001","ed25519_pub":"MzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM=","label":""}],"tenant_id":"0b9d6c1e-2f3a-4b5c-8d7e-9f0a1b2c3d4e","vault_key_epoch":1,"version":1}"#,
        canonical: "0000000101000000100b9d6c1e2f3a4b5c8d7e9f0a1b2c3d4e00000004000000010000000800000000000000070000000400000003000000106f1c2a4e8b3d4c5e9f701a2b3c4d5e6f0000002011111111111111111111111111111111111111111111111111111111111111110000000a53747564696f204d616300000020323032362d31322d30315430393a33303a30302e3132333435362b30303a303000000010a1b2c3d4e5f64a7b8c9d0e1f2a3b4c5d0000002022222222222222222222222222222222222222222222222222222222222222220000000c42c3bc726f2d504320e29c9300000019323032362d31322d31335431383a30353a34322b30313a303000000010000000000000400080000000000000010000002033333333333333333333333333333333333333333333333333333333333333330000000000000000",
        sha256: "74a4954ade82ad7ba2fb3ad2d371c4af01fd74f3c19059d2b34782c1e06178b7",
    },
    ];

    #[test]
    fn the_bytes_are_the_ones_the_app_made() {
        for v in VECTORS {
            let roster: SignedRoster = serde_json::from_str(v.json).unwrap();
            assert_eq!(
                hex::encode(canonical_bytes(&roster).unwrap()),
                v.canonical,
                "{}",
                v.name
            );
            assert_eq!(
                hex::encode(digest(&roster).unwrap()),
                v.sha256,
                "{}",
                v.name
            );
            // And the app's upload, which serialises the list through a JSON value.
            let again = serde_json::to_string(&serde_json::to_value(&roster).unwrap()).unwrap();
            assert_eq!(again, v.json, "{}", v.name);
        }
    }

    #[test]
    fn the_signup_list_has_the_all_zero_tenant() {
        let roster: SignedRoster = serde_json::from_str(VECTORS[0].json).unwrap();
        assert!(roster.tenant_id.is_nil());
        assert_eq!((roster.counter, roster.vault_key_epoch), (0, 0));
    }

    #[test]
    fn a_key_that_is_not_base64_is_refused() {
        let mut roster: SignedRoster = serde_json::from_str(VECTORS[0].json).unwrap();
        roster.devices[0].ed25519_pub = "not base64!".into();
        assert!(canonical_bytes(&roster).is_err());
    }
}
