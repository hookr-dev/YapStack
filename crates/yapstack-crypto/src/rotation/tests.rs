// SPDX-License-Identifier: AGPL-3.0-only
//! The §16.13 vectors, and the claims of §16.12 as far as they hold without a relay: KC1, KC2,
//! KC3, KC4 and KC12.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use ed25519_dalek::{SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::envelope::{
    builder_with_ephemeral, prologue, psk, seal_with, x25519_private, x25519_public,
};
use super::RotationError as E;
use super::*;
use crate::aead::{lp, seal_committing};
use crate::fingerprint::DeviceFingerprint;
use crate::roster::RosterDeviceEntry;
use crate::{hkdf, VERSION};

const TENANT: [u8; 16] = [0x11; 16];
const OTHER_TENANT: [u8; 16] = [0x12; 16];
/// A receiver, and the rotator.
const A: [u8; 16] = [0x22; 16];
const B: [u8; 16] = [0x33; 16];
const RECOVERY_AUTH: [u8; 32] = [0x44; 32];

fn seq<const N: usize>(start: u8) -> [u8; N] {
    std::array::from_fn(|i| start.wrapping_add(i as u8))
}

fn hx<const N: usize>(s: &str) -> [u8; N] {
    hex::decode(s).unwrap().try_into().unwrap()
}

fn public(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

/// Chosen so that clamping changes the private key in all three places.
fn a_seed() -> [u8; 32] {
    seq(0xe8)
}

fn b_seed() -> [u8; 32] {
    seq(0x50)
}

// ----------------------------------------------------------------------------------- vectors

const WRAP_PASSWORD: &str = "019c8eee103136a4b456afa4e32e4c193d59551aeaba45200825692f0a3ef1d632a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b78e71087a4a3220699138f192e7eb22819dc4286b65e1f94e908e65bf17b26cd53619e83c4df9efde69b70345cbc4943b";
const WRAP_RECOVERY: &str = "0143565da5ebe2270183bbf01c7a1a043e7d02499f1754aa06bccf5b6931baf061b0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c765e4c44e66b685e61346229041d3e4b78cbc0eb4242d6693b379216f802f8fa4140c853cf413174c872cbbd9ee6013f7";
const WRAP_PASSWORD_EPOCH_0: &str = "019c8eee103136a4b456afa4e32e4c193d59551aeaba45200825692f0a3ef1d632a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b74eb1c8ba8af2e0a951f83152272be2415d04e8aba521398e504ea57fd772ac15c727520ef17307da2d30e46aa489cbc2";
const WRAP_RECOVERY_EPOCH_0: &str = "0143565da5ebe2270183bbf01c7a1a043e7d02499f1754aa06bccf5b6931baf061b0b1b2b3b4b5b6b7b8b9babbbcbdbebfc0c1c2c3c4c5c6c7a524048ea6764526d386e250811324774c7cce74e4eda65373b9e1af40ef4f64164365a119d9703700f65f3b3f68b222";
const WRAPPED_KEYRING: &str = "01eef5620f925fca8071d59da3ba98ce1864f5fe09d4859ee306373bd51cee45f2c0c1c2c3c4c5c6c7c8c9cacbcccdcecfd0d1d2d3d4d5d6d7af284a0675736c831e5f91794282e24c3d0b218498683d73473f3563469d95fac35964203f7edc114e1e61dab4ae4b4df79f0ace11139346827717d2a959a415d352c5a87fdd8d037f2c0cbd67747bf7245035d1ea4f26ba";
const A_PUB: &str = "de8f149f39bde3c99971dc6141dda6afc1a185de14af7c52f702ff5aaaf51ae8";
const A_X_PUB: &str = "1273951d9b85ad183f741f27ec429a1cb51ecd48da2855ef555e602414135548";
const A_X_PRIV: &str = "c81aec9b009e8aa2275951d58dad3b43320f0cce9977bd5cbc6fe9178a84357c";
const A_PSK: &str = "e915ca37484b64a2948b15cf7c8e8c865c38ef1a2cfbbff740e36434cfd286ac";
const A_PROLOGUE: &str = "0000001b796170737461636b2e726f746174652e656e76656c6f70652e7631000000101111111111111111111111111111111100000004000000010000000400000002000000102222222222222222222222222222222200000020de8f149f39bde3c99971dc6141dda6afc1a185de14af7c52f702ff5aaaf51ae8";
const A_ENVELOPE: &str = "d89e3bad79437dbed9f843418304f460ff05c7fe81fe4a9577a804cb9367ff66da8a0b2ca183d89ddbb5dc7c469a97eb5a0b486bb1ceb57b31ce33c2c2e291d97efd037b3afe279b9d4b6ea820517903";
const B_PUB: &str = "3f7708d5f5cc2bc633b59d2b3a2ed92e7479220c6f08ade208bebcd8580ab93b";
const B_X_PUB: &str = "1084f97dcc3125bdd2c3ccbe57dc872fe246539a43565830f47e6e78257b3a72";
const B_X_PRIV: &str = "e84011319a84fe89c458c91bde3e134baa94041ef7c517860fd6e78cc6a1dc68";
const B_ENVELOPE: &str = "34e42d4af5ef94a07a3a84201b889d4cd1a743cb27b11b6a10438a8feb8e58478354278edf0b518dd3db3dbd9359ac5485a4fc4dde2d99f40d3bad4262a1ec750ca2b0789c62116a35b682443e5f53c9";
const PROOF_MESSAGE_SHA256: &str =
    "ff9632e3016f06a50df0ffb7bd7dcf00115c27daefb871ba8a10fae5cae45345";
const PROOF: &str = "935fb7c7c1cdbb8909b9a82285d396ddcd8bc2b612970ecaf2028070f200e9a77f6df05b22728ecc06da925fc235014ccba8347da874dc8a605d19917c186306";

fn from_key() -> [u8; 32] {
    seq(0x40)
}

fn to_key() -> [u8; 32] {
    seq(0x80)
}

#[test]
fn vectors_for_the_wraps() {
    let (master, recovery) = (seq(0x00), seq(0x20));
    for (kind, wrapping_key, nonce, epoch, key, expected) in [
        (
            VaultWrap::Password,
            master,
            0xa0,
            2,
            to_key(),
            WRAP_PASSWORD,
        ),
        (
            VaultWrap::Recovery,
            recovery,
            0xb0,
            2,
            to_key(),
            WRAP_RECOVERY,
        ),
        // What the apps write today (§4.2).
        (
            VaultWrap::Password,
            master,
            0xa0,
            0,
            from_key(),
            WRAP_PASSWORD_EPOCH_0,
        ),
        (
            VaultWrap::Recovery,
            recovery,
            0xb0,
            0,
            from_key(),
            WRAP_RECOVERY_EPOCH_0,
        ),
    ] {
        let made = wrap::seal_with_nonce(kind, &wrapping_key, &key, &TENANT, epoch, &seq(nonce));
        assert_eq!(hex::encode(made.unwrap()), expected);
        let expected: [u8; WRAP_BYTES] = hx(expected);
        let opened = open_vault_key(kind, &wrapping_key, &expected, &TENANT, epoch).unwrap();
        assert_eq!(*opened, key);
    }
}

fn vector_keyring() -> Keyring {
    let mut keyring = Keyring::new();
    keyring.add(1, &from_key());
    keyring.add(0, &seq(0x60));
    keyring
}

#[test]
fn vector_for_the_keyring() {
    let made = vector_keyring()
        .seal_with_nonce(&to_key(), &TENANT, 2, &seq(0xc0))
        .unwrap();
    assert_eq!(hex::encode(&made), WRAPPED_KEYRING);
    let opened = Keyring::open(&to_key(), &made, &TENANT, 2).unwrap();
    let keys: Vec<_> = opened.newest_first().map(|(e, k)| (e, *k)).collect();
    assert_eq!(keys, [(1, from_key()), (0, seq(0x60))]);
}

#[test]
fn vectors_for_the_converted_keys() {
    for (seed, ed, x_pub, x_priv) in [
        (a_seed(), A_PUB, A_X_PUB, A_X_PRIV),
        (b_seed(), B_PUB, B_X_PUB, B_X_PRIV),
    ] {
        assert_eq!(hex::encode(public(&seed)), ed);
        assert_eq!(hex::encode(x25519_public(&hx(ed)).unwrap()), x_pub);
        assert_eq!(hex::encode(*x25519_private(&seed)), x_priv);
    }
}

#[test]
fn vectors_for_the_envelopes() {
    for (client_id, seed, ephemeral, expected) in [
        (A, a_seed(), seq(0x10), A_ENVELOPE),
        (B, b_seed(), seq(0x30), B_ENVELOPE),
    ] {
        let to = Recipient {
            client_id: &client_id,
            public_key: &public(&seed),
        };
        let made = seal_with(
            builder_with_ephemeral(&ephemeral),
            &TENANT,
            1,
            &from_key(),
            &to_key(),
            &to,
        );
        assert_eq!(hex::encode(made.unwrap()), expected);
        let expected: [u8; ENVELOPE_BYTES] = hx(expected);
        let opened = open_envelope(&TENANT, 1, &from_key(), &client_id, &seed, &expected);
        assert_eq!(*opened.unwrap(), to_key());
    }
    let a = Recipient {
        client_id: &A,
        public_key: &hx(A_PUB),
    };
    assert_eq!(hex::encode(*psk(&from_key())), A_PSK);
    assert_eq!(hex::encode(prologue(&TENANT, 1, &a).unwrap()), A_PROLOGUE);
}

/// The receiver's side of `Noise_Npsk0_25519_ChaChaPoly_SHA256`, written from the Noise
/// specification without `snow`.
fn open_by_hand(
    from_key: &[u8; 32],
    seed: &[u8; 32],
    prologue: &[u8],
    envelope: &[u8; ENVELOPE_BYTES],
) -> Vec<u8> {
    let sha = |parts: &[&[u8]]| -> [u8; 32] { Sha256::digest(parts.concat()).into() };
    let mix = |ck: &[u8], ikm: &[u8], n: usize| hkdf::extract_expand(ck, ikm, &[], 32 * n);
    let me = SigningKey::from_bytes(seed).verifying_key().to_montgomery();
    let (e, sealed) = envelope.split_at(32);

    // The protocol name is longer than 32 bytes, so it is hashed.
    let ck = sha(&[b"Noise_Npsk0_25519_ChaChaPoly_SHA256"]);
    let h = sha(&[&ck, prologue]);
    let h = sha(&[&h, me.as_bytes()]);
    // psk
    let okm = mix(&ck, psk(from_key).as_slice(), 3);
    let (ck, h) = (&okm[..32], sha(&[&h, &okm[32..64]]));
    // e, which is also mixed into the key because there is a psk
    let h = sha(&[&h, e]);
    let okm = mix(ck, e, 2);
    let ck = &okm[..32];
    // es
    let mut shared = me;
    shared.0 = e.try_into().unwrap();
    let shared = shared.mul_clamped(*x25519_private(seed));
    let okm = mix(ck, shared.as_bytes(), 2);
    let payload = Payload {
        msg: sealed,
        aad: &h,
    };
    ChaCha20Poly1305::new(okm[32..].into())
        .decrypt(&[0u8; 12].into(), payload)
        .unwrap()
}

#[test]
fn the_envelope_opens_without_snow() {
    let to = Recipient {
        client_id: &A,
        public_key: &hx(A_PUB),
    };
    let prologue = prologue(&TENANT, 1, &to).unwrap();
    let fresh = seal_envelope(&TENANT, 1, &from_key(), &to_key(), &to).unwrap();
    for envelope in [hx(A_ENVELOPE), fresh] {
        assert_eq!(
            open_by_hand(&from_key(), &a_seed(), &prologue, &envelope),
            to_key()
        );
    }
}

fn vector_envelopes() -> [DeviceEnvelope; 2] {
    [(A, A_ENVELOPE), (B, B_ENVELOPE)].map(|(client_id, envelope)| DeviceEnvelope {
        client_id,
        envelope: hx(envelope),
    })
}

/// Calls `f` with the claim of the vector.
fn with_claim<T>(f: impl FnOnce(RotateClaim<'_>) -> T) -> T {
    f(RotateClaim {
        tenant_id: &TENANT,
        client_id: &B,
        from_epoch: 1,
        list_signature: &seq(0xd0),
        wrapped_vault_key_password: &hx(WRAP_PASSWORD),
        wrapped_vault_key_recovery: &hx(WRAP_RECOVERY),
        recovery_auth_key: &RECOVERY_AUTH,
        wrapped_keyring: &hex::decode(WRAPPED_KEYRING).unwrap(),
        envelopes: &vector_envelopes(),
    })
}

#[test]
fn vector_for_the_proof() {
    with_claim(|claim| {
        assert_eq!(
            hex::encode(Sha256::digest(claim.message().unwrap())),
            PROOF_MESSAGE_SHA256
        );
        assert_eq!(hex::encode(claim.sign(&b_seed()).unwrap()), PROOF);
        claim.verify(&public(&b_seed()), &hx(PROOF)).unwrap();
    });
}

// ------------------------------------------------------------------------------------- wraps

fn device(client_id: [u8; 16], seed: &[u8; 32]) -> RosterDeviceEntry {
    RosterDeviceEntry {
        client_id: Uuid::from_bytes(client_id),
        ed25519_pub: B64.encode(public(seed)),
        label: "Test".into(),
        added_at: String::new(),
    }
}

fn list(epoch: u32, counter: u64) -> SignedRoster {
    SignedRoster {
        version: 1,
        tenant_id: Uuid::from_bytes(TENANT),
        vault_key_epoch: epoch,
        counter,
        devices: vec![device(A, &a_seed()), device(B, &b_seed())],
    }
}

fn signed(list: &SignedRoster, vault_key: &[u8; 32]) -> [u8; 64] {
    sign::sign_roster(vault_key, &roster::canonical_bytes(list).unwrap())
}

/// KC1. Someone with an old key can sign any list with it, but the wrap they have names the
/// account and the epoch it was made for.
#[test]
fn kc1_a_list_cannot_claim_another_epoch_than_its_wrap() {
    let (root, old) = (seq(0x00), from_key());
    for kind in [VaultWrap::Password, VaultWrap::Recovery] {
        for epoch in [0, 3] {
            let wrap = seal_vault_key(kind, &root, &old, &TENANT, epoch).unwrap();
            let open = |tenant: &[u8; 16], claimed: u32| {
                let list = list(claimed, 9);
                let signature = signed(&list, &old);
                open_vault_key_for_list(kind, &root, &wrap, tenant, &list, &signature).map(|k| *k)
            };
            assert_eq!(open(&TENANT, epoch), Ok(old));
            for claimed in [0, 1, 2, 4, 53, u32::MAX] {
                if claimed != epoch {
                    assert_eq!(open(&TENANT, claimed), Err(E::Open), "{epoch} as {claimed}");
                }
            }
            if epoch > 0 {
                assert_eq!(open(&OTHER_TENANT, epoch), Err(E::Open));
            }
        }
    }
}

/// KC1. A list signed with any key but the one in the wrap is refused.
#[test]
fn kc1_the_list_must_be_signed_with_the_key_in_the_wrap() {
    let root = seq(0x00);
    let wrap = seal_vault_key(VaultWrap::Password, &root, &to_key(), &TENANT, 2).unwrap();
    let list = list(2, 9);
    let open = |signature| {
        open_vault_key_for_list(
            VaultWrap::Password,
            &root,
            &wrap,
            &TENANT,
            &list,
            &signature,
        )
        .map(|k| *k)
    };
    assert_eq!(open(signed(&list, &to_key())), Ok(to_key()));
    assert_eq!(open(signed(&list, &from_key())), Err(E::ListSignature));
}

#[test]
fn a_wrap_opens_only_as_its_own_kind_and_length() {
    let root = seq(0x00);
    for epoch in [0, 2] {
        let wrap = seal_vault_key(VaultWrap::Password, &root, &to_key(), &TENANT, epoch).unwrap();
        let as_recovery = open_vault_key(VaultWrap::Recovery, &root, &wrap, &TENANT, epoch);
        assert_eq!(as_recovery.err(), Some(E::Open));
    }
    // Made by someone who knows the wrapping key, so only the length is wrong.
    let aad = lp(&[
        &[VERSION],
        b"yapstack.wrap.vault.pw.v2",
        &TENANT,
        &2u32.to_be_bytes(),
    ]);
    for len in [0, 31, 33] {
        let wrap = seal_committing(&root, &seq(0xa0), &vec![7; len], &aad).unwrap();
        let opened = open_vault_key(VaultWrap::Password, &root, &wrap, &TENANT, 2);
        assert_eq!(opened.err(), Some(E::Malformed), "{len}");
    }
}

/// KC12. The check before a password change, a new recovery code, a removal and a rotation:
/// a device whose key is old, or belongs to a separate history, finds out.
#[test]
fn kc12_a_device_with_another_key_is_noticed() {
    let root = seq(0x00);
    for kind in [VaultWrap::Password, VaultWrap::Recovery] {
        let wrap = seal_vault_key(kind, &root, &to_key(), &TENANT, 2).unwrap();
        let holds = |root: &[u8; 32], epoch, key: &[u8; 32]| {
            wrap_holds(kind, root, &wrap, &TENANT, epoch, key)
        };
        assert!(holds(&root, 2, &to_key()));
        assert!(!holds(&root, 1, &from_key()), "the old key");
        assert!(!holds(&root, 2, &seq(0x99)), "another key, the same epoch");
        assert!(!holds(&root, 1, &to_key()), "the right key, an old epoch");
        assert!(!holds(&seq(0x01), 2, &to_key()), "a wrong password");
    }
}

// ----------------------------------------------------------------------------------- keyring

#[test]
fn a_keyring_keeps_every_key_once_and_newest_first() {
    let mut keyring = Keyring::new();
    // Two keys with one number, after a restored relay, and one above the current epoch.
    for (epoch, key) in [(1, 7), (5, 1), (0, 9), (1, 3), (1, 7)] {
        keyring.add(epoch, &[key; 32]);
    }
    let sealed = keyring.seal(&to_key(), &TENANT, 2).unwrap();
    let opened = Keyring::open(&to_key(), &sealed, &TENANT, 2).unwrap();
    let keys: Vec<_> = opened.newest_first().map(|(e, k)| (e, k[0])).collect();
    assert_eq!(keys, [(5, 1), (1, 7), (1, 3), (0, 9)]);
}

#[test]
fn a_keyring_opens_only_for_its_key_account_and_epoch() {
    let sealed = vector_keyring().seal(&to_key(), &TENANT, 2).unwrap();
    let open =
        |key: &[u8; 32], tenant: &[u8; 16], epoch| Keyring::open(key, &sealed, tenant, epoch).err();
    assert_eq!(open(&to_key(), &TENANT, 2), None);
    assert_eq!(open(&from_key(), &TENANT, 2), Some(E::Open));
    assert_eq!(open(&to_key(), &OTHER_TENANT, 2), Some(E::Open));
    assert_eq!(open(&to_key(), &TENANT, 3), Some(E::Open));
}

#[test]
fn a_keyring_must_be_whole_and_strictly_ascending() {
    let aad = lp(&[
        &[VERSION],
        b"yapstack.wrap.vault.keyring.v1",
        &TENANT,
        &2u32.to_be_bytes(),
    ]);
    let entry = |epoch: u8, key: u8| [&[0, 0, 0, epoch][..], &[key; 32]].concat();
    let open = |plain: &[u8]| {
        let sealed = seal_committing(&to_key(), &seq(0xc0), plain, &aad).unwrap();
        Keyring::open(&to_key(), &sealed, &TENANT, 2).err()
    };
    assert_eq!(open(&[entry(0, 1), entry(1, 1)].concat()), None);
    assert_eq!(open(&[entry(1, 1), entry(1, 2)].concat()), None);
    for bad in [
        [entry(1, 1), entry(0, 1)].concat(),
        [entry(1, 2), entry(1, 1)].concat(),
        [entry(1, 1), entry(1, 1)].concat(),
        entry(1, 1)[..35].to_vec(),
        [entry(0, 1), vec![0]].concat(),
    ] {
        assert_eq!(open(&bad), Some(E::Malformed));
    }
}

#[test]
fn a_keyring_never_holds_the_key_it_is_sealed_under() {
    let mut keyring = vector_keyring();
    keyring.add(1, &to_key());
    let sealed = keyring.seal(&to_key(), &TENANT, 2);
    assert_eq!(sealed.err(), Some(E::CurrentKeyInKeyring));
}

/// 64 KiB, which is 1,818 keys.
#[test]
fn a_keyring_has_a_size_limit() {
    let of = |n: u32| {
        let mut keyring = Keyring::new();
        for epoch in 0..n {
            keyring.add(epoch, &[1; 32]);
        }
        keyring.seal(&to_key(), &TENANT, n)
    };
    let largest = of(1818).unwrap();
    assert!(largest.len() <= MAX_WRAPPED_KEYRING_BYTES);
    assert!(Keyring::open(&to_key(), &largest, &TENANT, 1818).is_ok());
    assert_eq!(of(1819).err(), Some(E::KeyringTooLarge));
    let too_large = vec![VERSION; MAX_WRAPPED_KEYRING_BYTES + 1];
    let opened = Keyring::open(&to_key(), &too_large, &TENANT, 1);
    assert_eq!(opened.err(), Some(E::KeyringTooLarge));
}

/// The proof half of KC2: only a keyring with the anchor's own key speaks for a new key, not one
/// with another key of the same number.
#[test]
fn kc2_a_keyring_shows_whether_it_has_the_anchors_key() {
    let keyring = vector_keyring();
    assert!(keyring.has_key_of_list(&list_key(&from_key())));
    assert!(keyring.has_key_of_list(&list_key(&seq(0x60))));
    assert!(!keyring.has_key_of_list(&list_key(&seq(0x41))));
    assert!(
        !keyring.has_key_of_list(&from_key()),
        "the vault key itself"
    );
}

// ---------------------------------------------------------------------------------- envelope

/// KC3. Change one thing at a time.
#[test]
fn kc3_only_the_listed_device_with_the_old_key_opens_its_envelope() {
    let to = Recipient {
        client_id: &A,
        public_key: &public(&a_seed()),
    };
    let envelope = seal_envelope(&TENANT, 1, &from_key(), &to_key(), &to).unwrap();
    let open = |tenant: &[u8; 16], epoch, key: &[u8; 32], id: &[u8; 16], seed: &[u8; 32]| {
        open_envelope(tenant, epoch, key, id, seed, &envelope).map(|k| *k)
    };
    let (key, seed) = (from_key(), a_seed());
    assert_eq!(open(&TENANT, 1, &key, &A, &seed), Ok(to_key()));
    let refused = Err(E::Open);
    assert_eq!(open(&OTHER_TENANT, 1, &key, &A, &seed), refused, "account");
    assert_eq!(open(&TENANT, 2, &key, &A, &seed), refused, "epoch");
    assert_eq!(open(&TENANT, 1, &seq(0x41), &A, &seed), refused, "psk");
    assert_eq!(open(&TENANT, 1, &key, &B, &seed), refused, "client id");
    // The removed device: it has the old key and every id, but not this device's seed.
    assert_eq!(open(&TENANT, 1, &key, &A, &b_seed()), refused, "device key");

    for i in 0..ENVELOPE_BYTES {
        let mut changed = envelope;
        changed[i] ^= 1;
        let opened = open_envelope(&TENANT, 1, &key, &A, &seed, &changed);
        assert!(opened.is_err(), "byte {i}");
    }
}

/// The prologue names the recipient's key as it is in the list, so a sender who converts the
/// right key but names another one is refused.
#[test]
fn kc3_the_envelope_names_the_key_in_the_list() {
    let named = public(&b_seed());
    let x_pub = x25519_public(&public(&a_seed())).unwrap();
    let prologue = prologue(
        &TENANT,
        1,
        &Recipient {
            client_id: &A,
            public_key: &named,
        },
    )
    .unwrap();
    let psk = psk(&from_key());
    let mut envelope = [0u8; ENVELOPE_BYTES];
    builder_with_ephemeral(&seq(0x10))
        .remote_public_key(&x_pub)
        .and_then(|b| b.psk(0, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(snow::Builder::build_initiator)
        .and_then(|mut s| s.write_message(&to_key(), &mut envelope))
        .unwrap();
    let opened = open_envelope(&TENANT, 1, &from_key(), &A, &a_seed(), &envelope);
    assert_eq!(opened.err(), Some(E::Open));
}

/// An envelope as someone with the old key and their own code can make it.
fn raw_envelope(payload: &[u8]) -> Vec<u8> {
    let public_key = public(&a_seed());
    let to = Recipient {
        client_id: &A,
        public_key: &public_key,
    };
    let (x_pub, psk) = (x25519_public(&public_key).unwrap(), psk(&from_key()));
    let prologue = prologue(&TENANT, 1, &to).unwrap();
    let mut out = vec![0u8; 48 + payload.len()];
    builder_with_ephemeral(&seq(0x10))
        .remote_public_key(&x_pub)
        .and_then(|b| b.psk(0, &psk))
        .and_then(|b| b.prologue(&prologue))
        .and_then(snow::Builder::build_initiator)
        .and_then(|mut s| s.write_message(payload, &mut out))
        .unwrap();
    out
}

#[test]
fn an_envelope_with_another_payload_length_is_refused() {
    let open = |envelope: &[u8]| {
        open_envelope(&TENANT, 1, &from_key(), &A, &a_seed(), envelope).map(|k| *k)
    };
    assert_eq!(open(&raw_envelope(&to_key())), Ok(to_key()));
    for len in [0, 31, 33] {
        assert_eq!(
            open(&raw_envelope(&vec![7; len])),
            Err(E::Malformed),
            "{len}"
        );
    }
}

fn point(first: u8, rest: u8, last: u8) -> [u8; 32] {
    let mut bytes = [rest; 32];
    (bytes[0], bytes[31]) = (first, last);
    bytes
}

/// KC3. The rotator seals to no key whose agreement others could predict.
#[test]
fn kc3_unusable_device_keys_are_refused() {
    let order_2 = VerifyingKey::from_bytes(&point(0xec, 0xff, 0x7f)).unwrap();
    let mixed = SigningKey::from_bytes(&a_seed())
        .verifying_key()
        .to_edwards()
        + order_2.to_edwards();
    for (name, key) in [
        ("not a point", point(2, 0, 0)),
        ("the identity, order 1", point(1, 0, 0)),
        ("order 2", order_2.to_bytes()),
        ("order 4", [0; 32]),
        ("off the main subgroup", mixed.compress().to_bytes()),
    ] {
        let to = Recipient {
            client_id: &A,
            public_key: &key,
        };
        let sealed = seal_envelope(&TENANT, 1, &from_key(), &to_key(), &to);
        assert_eq!(sealed.err(), Some(E::DeviceKey), "{name}");
    }
}

/// KC3. With an all-zero `e` everyone who has the old key can compute the key agreement. This
/// message is right in every other way, as `open_by_hand` shows.
#[test]
fn kc3_an_all_zero_key_agreement_is_refused() {
    let public_key = public(&a_seed());
    let to = Recipient {
        client_id: &A,
        public_key: &public_key,
    };
    let prologue = prologue(&TENANT, 1, &to).unwrap();
    let e = [0u8; 32];
    let sha = |parts: &[&[u8]]| -> [u8; 32] { Sha256::digest(parts.concat()).into() };
    let mix = |ck: &[u8], ikm: &[u8], n: usize| hkdf::extract_expand(ck, ikm, &[], 32 * n);
    let ck = sha(&[b"Noise_Npsk0_25519_ChaChaPoly_SHA256"]);
    let h = sha(&[
        &sha(&[&ck, &prologue]),
        &x25519_public(&public_key).unwrap(),
    ]);
    let okm = mix(&ck, psk(&from_key()).as_slice(), 3);
    let h = sha(&[&sha(&[&h, &okm[32..64]]), &e]);
    let okm = mix(&okm[..32], &e, 2);
    let okm = mix(&okm[..32], &[0; 32], 2);
    let payload = Payload {
        msg: &to_key(),
        aad: &h,
    };
    let sealed = ChaCha20Poly1305::new(okm[32..].into())
        .encrypt(&[0u8; 12].into(), payload)
        .unwrap();
    let envelope: [u8; ENVELOPE_BYTES] = [&e[..], &sealed].concat().try_into().unwrap();

    assert_eq!(
        open_by_hand(&from_key(), &a_seed(), &prologue, &envelope),
        to_key()
    );
    let opened = open_envelope(&TENANT, 1, &from_key(), &A, &a_seed(), &envelope);
    assert_eq!(opened.err(), Some(E::Open));
}

#[test]
fn the_last_epoch_cannot_be_passed() {
    assert_eq!(next_epoch(u32::MAX - 1), Ok(u32::MAX));
    assert_eq!(next_epoch(u32::MAX), Err(E::LastEpoch));
}

/// The other tests choose their own values, so only this one notices a draw that stopped working.
#[test]
fn every_random_value_is_drawn_again() {
    let to = Recipient {
        client_id: &A,
        public_key: &public(&a_seed()),
    };
    let draw = || {
        let wrap = seal_vault_key(VaultWrap::Password, &seq(0), &to_key(), &TENANT, 2).unwrap();
        let keyring = vector_keyring().seal(&to_key(), &TENANT, 2).unwrap();
        let envelope = seal_envelope(&TENANT, 1, &from_key(), &to_key(), &to).unwrap();
        [
            wrap[33..57].to_vec(),
            keyring[33..57].to_vec(),
            envelope[..32].to_vec(),
        ]
    };
    let (first, second) = (draw(), draw());
    for (a, b) in first.iter().zip(&second) {
        assert_ne!(a, b);
        assert!(a.iter().any(|x| *x != 0));
    }
    assert_ne!(first[0], first[1]);
}

// ------------------------------------------------------------------------------------- proof

#[test]
fn a_proof_holds_for_exactly_what_was_signed() {
    let key = public(&b_seed());
    let proof = hx(PROOF);
    with_claim(|c| {
        let refused = |changed: RotateClaim| changed.verify(&key, &proof) == Err(E::Proof);
        assert_eq!(c.verify(&key, &proof), Ok(()));
        assert!(refused(RotateClaim { tenant_id: &A, ..c }));
        assert!(refused(RotateClaim { client_id: &A, ..c }));
        assert!(refused(RotateClaim { from_epoch: 2, ..c }));
        assert!(refused(RotateClaim {
            list_signature: &[1; 64],
            ..c
        }));
        assert!(refused(RotateClaim {
            wrapped_vault_key_password: c.wrapped_vault_key_recovery,
            ..c
        }));
        assert!(refused(RotateClaim {
            wrapped_vault_key_recovery: c.wrapped_vault_key_password,
            ..c
        }));
        assert!(refused(RotateClaim {
            recovery_auth_key: &[0x45; 32],
            ..c
        }));
        assert!(refused(RotateClaim {
            wrapped_keyring: &[1; 109],
            ..c
        }));
        let mut envelopes = vector_envelopes();
        envelopes[1].envelope[79] ^= 1;
        assert!(refused(RotateClaim {
            envelopes: &envelopes,
            ..c
        }));
        let mut envelopes = vector_envelopes();
        envelopes[0].client_id = [0x21; 16];
        assert!(refused(RotateClaim {
            envelopes: &envelopes,
            ..c
        }));
        assert!(refused(RotateClaim {
            envelopes: &vector_envelopes()[..1],
            ..c
        }));
        assert_eq!(c.verify(&public(&a_seed()), &proof), Err(E::Proof));
    });
}

#[test]
fn the_proof_takes_envelopes_in_one_order_and_once() {
    let [a, b] = vector_envelopes();
    with_claim(|c| {
        for envelopes in [[b, a], [a, a]] {
            let claim = RotateClaim {
                envelopes: &envelopes,
                ..c
            };
            assert_eq!(claim.sign(&b_seed()), Err(E::EnvelopeOrder));
            assert_eq!(
                claim.verify(&public(&b_seed()), &hx(PROOF)),
                Err(E::EnvelopeOrder)
            );
        }
    });
}

/// With a key of small order, loose checking takes one signature for any message.
#[test]
fn the_proof_is_checked_strictly() {
    let identity = point(1, 0, 0);
    let mut proof = [0u8; 64];
    proof[0] = 1;
    with_claim(|claim| {
        let message = claim.message().unwrap();
        assert!(sign::verify_roster(&identity, &message, &proof).is_ok());
        assert_eq!(claim.verify(&identity, &proof), Err(E::Proof));
    });
}

// --------------------------------------------------------------------------------------- KC4

const FIRST: u32 = 4;
const COUNTER: u64 = 10;

/// The key of each epoch from `FIRST`.
fn key_at(epoch: u32) -> [u8; 32] {
    [0x70 + u8::try_from(epoch).unwrap(); 32]
}

struct Served {
    vault_key_epoch: u32,
    list: SignedRoster,
    list_signature: [u8; 64],
    wrapped_keyring: Vec<u8>,
    envelopes: Vec<(u32, u32, Vec<u8>)>,
}

/// What a relay serves device A after `n` honest rotations.
fn rotated(n: u32) -> Served {
    let last = FIRST + n;
    let list = list(last, COUNTER + u64::from(n));
    let to = Recipient {
        client_id: &A,
        public_key: &public(&a_seed()),
    };
    Served {
        vault_key_epoch: last,
        list_signature: signed(&list, &key_at(last)),
        list,
        wrapped_keyring: keyring_of(FIRST..last)
            .seal(&key_at(last), &TENANT, last)
            .unwrap(),
        envelopes: (FIRST..last)
            .map(|e| {
                let sealed = seal_envelope(&TENANT, e, &key_at(e), &key_at(e + 1), &to);
                (e, e + 1, sealed.unwrap().to_vec())
            })
            .collect(),
    }
}

fn keyring_of(epochs: impl Iterator<Item = u32>) -> Keyring {
    let mut keyring = Keyring::new();
    epochs.for_each(|e| keyring.add(e, &key_at(e)));
    keyring
}

impl Served {
    /// Change the list and sign it again with the current key.
    fn relist(mut self, edit: impl FnOnce(&mut SignedRoster)) -> Self {
        edit(&mut self.list);
        self.list_signature = signed(&self.list, &key_at(self.vault_key_epoch));
        self
    }

    fn rekeyring(mut self, keyring: &Keyring) -> Self {
        let epoch = self.vault_key_epoch;
        self.wrapped_keyring = keyring.seal(&key_at(epoch), &TENANT, epoch).unwrap();
        self
    }

    fn adopt(&self) -> Result<Adopted, E> {
        self.adopt_after_removing(&[])
    }

    fn adopt_after_removing(&self, removed_devices: &[DeviceFingerprint]) -> Result<Adopted, E> {
        // A key only this device still has, from before a restored relay.
        let mut keyring = Keyring::new();
        keyring.add(FIRST, &[1; 32]);
        let envelopes: Vec<_> = self
            .envelopes
            .iter()
            .map(|(from_epoch, to_epoch, envelope)| ReceivedEnvelope {
                from_epoch: *from_epoch,
                to_epoch: *to_epoch,
                envelope,
            })
            .collect();
        Receiver {
            tenant_id: &TENANT,
            client_id: &A,
            device_seed: &a_seed(),
            epoch: FIRST,
            vault_key: &key_at(FIRST),
            keyring: &keyring,
            list_counter: COUNTER,
            removed_devices,
        }
        .adopt(&AccountKeys {
            vault_key_epoch: self.vault_key_epoch,
            list: &self.list,
            list_signature: &self.list_signature,
            wrapped_keyring: &self.wrapped_keyring,
            envelopes: &envelopes,
        })
    }
}

#[test]
fn a_receiver_follows_one_and_three_rotations_and_drops_no_key() {
    for n in [1, 3] {
        let adopted = rotated(n).adopt().ok().unwrap();
        assert_eq!(adopted.epoch, FIRST + n);
        assert_eq!(*adopted.vault_key, key_at(FIRST + n));
        for e in FIRST..FIRST + n {
            assert!(adopted.keyring.contains(e, &key_at(e)));
        }
        assert!(adopted.keyring.contains(FIRST, &[1; 32]), "its own");
    }
}

/// KC4. Each check of §16.5 broken alone.
#[test]
fn kc4_a_receiver_adopts_only_a_valid_chain() {
    let cases: Vec<(&str, Served, E)> = vec![
        // 1. The chain.
        (
            "no envelope",
            Served {
                envelopes: vec![],
                ..rotated(3)
            },
            E::Chain,
        ),
        ("the first is missing", without_envelope(0), E::Chain),
        (
            "one in the middle is missing",
            without_envelope(1),
            E::Chain,
        ),
        ("the last is missing", without_envelope(2), E::Chain),
        ("another start", relabelled(|e| e.0 -= 1), E::Chain),
        ("another end", relabelled(|e| e.1 += 1), E::Chain),
        (
            "the relay names another epoch",
            Served {
                vault_key_epoch: FIRST + 4,
                ..rotated(3)
            },
            E::Chain,
        ),
        (
            "a jump in the numbers, although everything else agrees with it",
            jump(),
            E::Chain,
        ),
        (
            "a newer list, but no new key",
            rotated(0).relist(|l| l.counter += 1),
            E::Chain,
        ),
        // 2. Each opens with the key before it.
        ("made with another key", foreign_envelope(), E::Open),
        // 3. The list.
        (
            "signed with the key before",
            {
                let mut served = rotated(3);
                served.list_signature = signed(&served.list, &key_at(FIRST + 2));
                served
            },
            E::ListSignature,
        ),
        (
            "another epoch",
            rotated(3).relist(|l| l.vault_key_epoch -= 1),
            E::ListEpoch,
        ),
        (
            "another account",
            rotated(3).relist(|l| l.tenant_id = Uuid::from_bytes(OTHER_TENANT)),
            E::ListAccount,
        ),
        (
            "without this device",
            rotated(3).relist(|l| drop(l.devices.remove(0))),
            E::NotListed,
        ),
        (
            "this device with another key",
            rotated(3).relist(|l| l.devices[0] = device(A, &[9; 32])),
            E::NotListed,
        ),
        (
            "this key under another id",
            rotated(3).relist(|l| l.devices[0] = device([9; 16], &a_seed())),
            E::NotListed,
        ),
        (
            "the counter it has",
            rotated(3).relist(|l| l.counter = COUNTER),
            E::ListCounter,
        ),
        // 4. The keyring.
        (
            "a keyring under another key",
            Served {
                wrapped_keyring: keyring_of(FIRST..FIRST + 3)
                    .seal(&[2; 32], &TENANT, FIRST + 3)
                    .unwrap(),
                ..rotated(3)
            },
            E::Open,
        ),
        (
            "a keyring without the first key",
            rotated(3).rekeyring(&keyring_of(FIRST + 1..FIRST + 3)),
            E::KeyringIncomplete,
        ),
        (
            "a keyring without a key in the middle",
            rotated(3).rekeyring(&{
                let mut keyring = keyring_of(FIRST..FIRST + 1);
                keyring.add(FIRST + 1, &[3; 32]);
                keyring.add(FIRST + 2, &key_at(FIRST + 2));
                keyring
            }),
            E::KeyringIncomplete,
        ),
        (
            "a keyring with a key under another number",
            rotated(3).rekeyring(&{
                let mut keyring = keyring_of(FIRST..FIRST + 2);
                keyring.add(FIRST, &key_at(FIRST + 2));
                keyring
            }),
            E::KeyringIncomplete,
        ),
    ];
    for (name, served, expected) in cases {
        assert_eq!(served.adopt().err(), Some(expected), "{name}");
    }
    // By key, so another id doesn't help. The fingerprints were made outside this crate.
    let [a, b] = ["25ETQ2D5M6ZGUEA7", "KWKGWVA6F5AOSYVR"].map(|f| f.parse().unwrap());
    for served in [
        rotated(3),
        rotated(3).relist(|l| l.devices[1] = device([9; 16], &b_seed())),
        // This device's own id twice, the second time with the removed key.
        rotated(3).relist(|l| l.devices[1] = device(A, &b_seed())),
    ] {
        let adopted = served.adopt_after_removing(&[a, b]);
        assert_eq!(adopted.err(), Some(E::BringsBackRemoved));
        assert!(
            served
                .adopt_after_removing(std::slice::from_ref(&a))
                .is_ok(),
            "its own"
        );
    }
}

fn without_envelope(i: usize) -> Served {
    let mut served = rotated(3);
    served.envelopes.remove(i);
    served
}

/// The second envelope with another label, and nothing else changed.
fn relabelled(edit: impl FnOnce(&mut (u32, u32, Vec<u8>))) -> Served {
    let mut served = rotated(3);
    edit(&mut served.envelopes[1]);
    served
}

/// One rotation that calls its key `FIRST + 9`.
fn jump() -> Served {
    let (key, epoch) = (key_at(FIRST + 1), FIRST + 9);
    let mut served = rotated(1);
    served.envelopes[0].1 = epoch;
    served.vault_key_epoch = epoch;
    served.list.vault_key_epoch = epoch;
    served.list_signature = signed(&served.list, &key);
    served.wrapped_keyring = keyring_of(FIRST..FIRST + 1)
        .seal(&key, &TENANT, epoch)
        .unwrap();
    served
}

fn foreign_envelope() -> Served {
    let mut served = rotated(3);
    let to = Recipient {
        client_id: &A,
        public_key: &public(&a_seed()),
    };
    let foreign = seal_envelope(&TENANT, FIRST + 1, &[2; 32], &key_at(FIRST + 2), &to);
    served.envelopes[1].2 = foreign.unwrap().to_vec();
    served
}
