// SPDX-License-Identifier: AGPL-3.0-only
//! Signing the account's device list, and checking the one a relay serves (CRYPTO_SPEC §7).

use base64::Engine as _;
use uuid::Uuid;

use yapstack_common::auth::DeviceInfo;
use yapstack_crypto::roster::{self, RosterDeviceEntry, SignedRoster};

use crate::B64;

// ----- Signed device roster (§7.3). The types and canonical encoder are shared with the
// relay in `yapstack_crypto::roster`.

/// The CRYPTO_SPEC §7.5.5 fingerprint: `SHA-256(bytes)[..10]` → RFC4648 base32 (upper, no
/// pad) → 16 chars, returned ungrouped (the UI groups it 4×4). Applied to a device's
/// `ed25519_pub` (device fingerprint) and to a roster's canonical bytes (roster
/// fingerprint / "security code", shown next to `vault_key_epoch`).
pub fn sha256_fingerprint(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(bytes);
    data_encoding::BASE32_NOPAD.encode(&hash[..10])
}

/// The public half of the vault-derived Ed25519 roster signing key (§7.2). This is the
/// key a bootstrapping device derives from the vault key it just unwrapped and verifies
/// the served roster against (§7.5 step 2) — the relay holds no such key and cannot forge.
pub fn roster_verifying_pub(vault_key: &[u8; 32]) -> [u8; 32] {
    yapstack_crypto::sign::roster_signing_key(vault_key)
        .verifying_key()
        .to_bytes()
}

/// What [`verify_roster_signed`] says about a list that this vault key didn't sign.
pub const LIST_NOT_SIGNED_BY_KEY: &str =
    "roster signature verification FAILED — refusing hostile/forged roster";

pub const NO_SIGNED_LIST: &str = "relay served no signed roster for this account";

/// The key and the list of an account don't belong together: no backup explains that.
pub const LIST_DOESNT_FIT_KEY: &str = "The device list on your Relay doesn't fit this account's \
     key. Nothing was changed. Ask whoever runs the Relay.";

pub const LIST_OF_ANOTHER_ACCOUNT: &str =
    "The device list on your Relay belongs to another account. Nothing was saved.";

/// The verification core (§7.5 step 2), returning the FULLY
/// PARSED verified roster and its fingerprint. The approval path needs the whole verified
/// membership so it can carry it forward (never re-deriving membership from the untrusted
/// `GET /devices` index). Derive the roster public key from the locally unwrapped vault key and
/// check the Ed25519 signature over the canonical bytes. The §7.4 comparison with the saved
/// list is `saved_list::save_list` and `saved_list::store_signed_in`.
pub fn verify_roster_signed(
    device_list: Option<&serde_json::Value>,
    signature_b64: Option<&str>,
    vault_key: &[u8; 32],
) -> Result<(SignedRoster, String), String> {
    let (Some(value), Some(sig_b64)) = (device_list, signature_b64) else {
        return Err(NO_SIGNED_LIST.into());
    };
    let roster: SignedRoster =
        serde_json::from_value(value.clone()).map_err(|e| format!("malformed roster JSON: {e}"))?;
    let canonical = roster::canonical_bytes(&roster)?;
    let sig_bytes = B64
        .decode(sig_b64.as_bytes())
        .map_err(|_| "roster signature: invalid base64".to_string())?;
    let sig: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| "roster signature: expected 64 bytes".to_string())?;
    let pubk = roster_verifying_pub(vault_key);
    // §7.5 step 2: the vault-derived roster key must have authored this roster.
    yapstack_crypto::sign::verify_roster(&pubk, &canonical, &sig)
        .map_err(|_| LIST_NOT_SIGNED_BY_KEY.to_string())?;
    // Whether it is older than or different from the saved one is checked where it is saved
    // (`saved_list`), against what is saved at that moment.
    let fp = sha256_fingerprint(&canonical);
    Ok((roster, fp))
}

/// The signed list must be for the account the relay signed this device in to. The saved list
/// is looked up by that account, so a relay must not be able to name another one.
/// The first list of an account is signed before the relay assigns the tenant, so it names
/// the nil tenant (signup, below). Returns whether the list is that one.
pub fn check_roster_names_account(roster: &SignedRoster, tenant_id: Uuid) -> Result<bool, String> {
    let first = roster.counter == 0 && roster.tenant_id.is_nil();
    if roster.tenant_id != tenant_id && !first {
        return Err(LIST_OF_ANOTHER_ACCOUNT.to_string());
    }
    Ok(first)
}

/// Tamper check on a fetched roster (§5.4): the relay's plaintext `counter` column must
/// match the signature-bound counter inside the verified canonical roster. A mismatch means
/// the advisory column diverged from the signed content (only possible via tampering or a
/// relay bug) — refuse to sign on it and surface.
pub fn check_relay_counter_matches_signed(plaintext: i64, verified: u64) -> Result<(), String> {
    if plaintext as u64 != verified {
        return Err(
            "relay's plaintext roster counter disagrees with the signed \
             roster — refusing to sign (possible tamper)"
                .to_string(),
        );
    }
    Ok(())
}

/// Canonicalise and sign a roster with the vault-derived key (CRYPTO_SPEC §7.2), returning
/// the JSON `device_list`, the base64 signature and the roster fingerprint (§7.5.5) that
/// every upload path (signup, approval, removal, recovery re-bootstrap) sends and persists.
pub fn sign_roster_for_upload(
    roster: &SignedRoster,
    vault_key: &[u8; 32],
) -> Result<(serde_json::Value, String, String), String> {
    let canonical = roster::canonical_bytes(roster)?;
    let signature = yapstack_crypto::sign::sign_roster(vault_key, &canonical);
    let roster_fp = sha256_fingerprint(&canonical);
    let device_list_value =
        serde_json::to_value(roster).map_err(|e| format!("roster encode: {e}"))?;
    Ok((device_list_value, B64.encode(signature), roster_fp))
}

/// Build the NEW roster membership for an approval (§7.5 step 3), from the VERIFIED
/// previous roster carried forward + the single fingerprint-verified target device.
///
/// The relay's `GET /devices` index is used ONLY to discover the pending target's public
/// material; it is NEVER the membership source (a compromised relay can flip any row's
/// advisory `status` to `active`, so folding on that value would sign a membership the
/// vault-key holder never intended). Existing members are copied verbatim from the last
/// VERIFIED roster (no v1 eviction: every prior member carries forward), so their keys
/// come solely from the signed roster and the relay's `/devices` view of them is never
/// consulted.
pub fn build_roster_membership(
    verified_prev: &[RosterDeviceEntry],
    get_devices: &[DeviceInfo],
    target: &DeviceInfo,
) -> Result<Vec<RosterDeviceEntry>, String> {
    let mut entries: Vec<RosterDeviceEntry> = Vec::with_capacity(verified_prev.len() + 1);
    for prev in verified_prev {
        // Tamper check (§0 hostile-relay threat model): if the relay reports this member with a
        // different key than the one the last verified roster bound, refuse to sign and surface.
        if let Some(relay) = get_devices.iter().find(|d| d.client_id == prev.client_id) {
            if relay.ed25519_pub != prev.ed25519_pub {
                return Err(format!(
                    "relay reports a different ed25519_pub for existing member {} than the \
                     last signed roster — refusing to sign (possible tamper)",
                    prev.client_id
                ));
            }
        }
        entries.push(prev.clone());
    }
    // Add the fingerprint-verified target (unless it is already a carried-forward member).
    if !entries.iter().any(|e| e.client_id == target.client_id) {
        entries.push(RosterDeviceEntry {
            client_id: target.client_id,
            ed25519_pub: target.ed25519_pub.clone(),
            label: target.label.clone(),
            added_at: target.added_at.clone(),
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;

    #[test]
    fn relay_plaintext_counter_must_match_the_signed_one() {
        // §5.4: the relay's advisory `counter` column is never trusted, but a value that
        // disagrees with the signature-bound counter is a tamper signal and stops the
        // ceremony before anything is signed.
        assert!(check_relay_counter_matches_signed(7, 7).is_ok());
        assert!(check_relay_counter_matches_signed(6, 7).is_err());
        assert!(check_relay_counter_matches_signed(8, 7).is_err());
        assert!(check_relay_counter_matches_signed(-1, 0).is_err());
    }

    #[test]
    fn a_saved_list_fingerprint_is_unchanged() {
        // The fingerprint a saved anchor holds for this list, as the app's own encoder made it
        // before the encoder moved to `yapstack_crypto::roster`. If it changed, every saved
        // anchor would stop matching the list it was saved from.
        let json = r#"{"counter":7,"devices":[{"added_at":"2026-12-01T09:30:00.123456+00:00","client_id":"6f1c2a4e-8b3d-4c5e-9f70-1a2b3c4d5e6f","ed25519_pub":"ERERERERERERERERERERERERERERERERERERERERERE=","label":"Studio Mac"},{"added_at":"2026-12-13T18:05:42+01:00","client_id":"a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d","ed25519_pub":"IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=","label":"Büro-PC ✓"},{"added_at":"","client_id":"00000000-0000-4000-8000-000000000001","ed25519_pub":"MzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzM=","label":""}],"tenant_id":"0b9d6c1e-2f3a-4b5c-8d7e-9f0a1b2c3d4e","vault_key_epoch":1,"version":1}"#;
        let roster: SignedRoster = serde_json::from_str(json).unwrap();
        assert_eq!(
            sha256_fingerprint(&roster::canonical_bytes(&roster).unwrap()),
            "OSSJKSW6QKWXXIX3"
        );
    }

    #[test]
    fn roster_roundtrip_signs_and_verifies() {
        // A roster authored under a vault key verifies against that vault's roster pubkey,
        // and a different vault key's pubkey rejects it (§7.5 step 2).
        let vault_key = [3u8; 32];
        let dev_pub = SigningKey::from_bytes(&[9u8; 32])
            .verifying_key()
            .to_bytes();
        let roster = SignedRoster {
            version: 1,
            tenant_id: Uuid::nil(),
            vault_key_epoch: 0,
            counter: 0,
            devices: vec![RosterDeviceEntry {
                client_id: Uuid::from_u128(1),
                ed25519_pub: B64.encode(dev_pub),
                label: "test".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
            }],
        };
        let canonical = roster::canonical_bytes(&roster).unwrap();
        let sig = yapstack_crypto::sign::sign_roster(&vault_key, &canonical);
        let value = serde_json::to_value(&roster).unwrap();

        let (verified, _fp) =
            verify_roster_signed(Some(&value), Some(&B64.encode(sig)), &vault_key).unwrap();
        assert_eq!((verified.vault_key_epoch, verified.counter), (0, 0));
        assert!(verified
            .devices
            .iter()
            .any(|d| d.client_id == Uuid::from_u128(1)));

        // Wrong vault key → verification fails.
        assert!(verify_roster_signed(Some(&value), Some(&B64.encode(sig)), &[4u8; 32]).is_err());
    }

    #[test]
    fn build_roster_membership_carries_verified_prev_and_adds_target() {
        // Finding #2 regression gate: the NEW roster's membership is authored from the
        // VERIFIED previous roster carried forward (with ITS OWN key) + the single verified
        // target — the relay's advisory `GET /devices` status is never a membership source.
        let self_id = Uuid::from_u128(1);
        let target_id = Uuid::from_u128(2);
        let self_pub = B64.encode([0x11u8; 32]);
        let target_pub = B64.encode([0x22u8; 32]);

        let verified_prev = vec![RosterDeviceEntry {
            client_id: self_id,
            ed25519_pub: self_pub.clone(),
            label: "self".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
        }];
        let target = DeviceInfo {
            client_id: target_id,
            ed25519_pub: target_pub.clone(),
            label: "target".into(),
            platform: String::new(),
            status: "pending".into(),
            added_at: "2026-02-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };

        let entries = build_roster_membership(&verified_prev, &[], &target).unwrap();
        let ids: Vec<Uuid> = entries.iter().map(|e| e.client_id).collect();
        assert_eq!(
            ids,
            vec![self_id, target_id],
            "only the carried-forward verified member + the verified target are signed"
        );

        // A target that is already a carried-forward member is not duplicated.
        let entries2 = build_roster_membership(
            &verified_prev,
            &[],
            &DeviceInfo {
                client_id: self_id,
                ed25519_pub: self_pub.clone(),
                label: "self".into(),
                platform: String::new(),
                status: "active".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
                sync_capability: 0,
                capability_seen_at: None,
                declined: false,
                request_id: None,
            },
        )
        .unwrap();
        assert_eq!(entries2.len(), 1);
    }

    #[test]
    fn build_roster_membership_hard_fails_on_member_pubkey_substitution() {
        // Finding #2 (f): if the relay reports a DIFFERENT ed25519_pub for an existing
        // verified member, refuse to sign — never carry the substituted key forward.
        let self_id = Uuid::from_u128(1);
        let target_id = Uuid::from_u128(2);
        let verified_prev = vec![RosterDeviceEntry {
            client_id: self_id,
            ed25519_pub: B64.encode([0x11u8; 32]),
            label: "self".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
        }];
        let target = DeviceInfo {
            client_id: target_id,
            ed25519_pub: B64.encode([0x22u8; 32]),
            label: "target".into(),
            platform: String::new(),
            status: "pending".into(),
            added_at: "2026-02-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        };
        // Relay reports self with a SUBSTITUTED key.
        let get_devices = vec![DeviceInfo {
            client_id: self_id,
            ed25519_pub: B64.encode([0xEEu8; 32]),
            label: "self".into(),
            platform: String::new(),
            status: "active".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
            sync_capability: 0,
            capability_seen_at: None,
            declined: false,
            request_id: None,
        }];
        let err = build_roster_membership(&verified_prev, &get_devices, &target).unwrap_err();
        assert!(err.contains("different ed25519_pub"), "got: {err}");
    }
}
