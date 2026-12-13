// SPDX-License-Identifier: AGPL-3.0-only
//! Tests for CRYPTO_SPEC §15.13 (claims PC1, PC2, PC4 and the simulation half of PC8), the
//! §15.14 vectors, and hostile input. Every random value comes from a seed.
//!
//! The seeded fuzz and simulation loops are short by default. For a long run:
//! `YAPSTACK_PAIRING_SCALE=100 cargo test --release -p yapstack-crypto pairing`.

use rand::rngs::StdRng;
use rand::{Rng, RngCore, SeedableRng};
use snow::{Builder, HandshakeState, TransportState};
use zeroize::Zeroizing;

use super::wire::{self, DeviceMessage, GrantMessage};
use super::*;
use crate::aead::lp;

const URL: &str = "https://relay.example.com";
const NOISE: &str = "Noise_NKpsk0_25519_ChaChaPoly_SHA256";

fn hx(s: &str) -> Vec<u8> {
    hex::decode(s.split_whitespace().collect::<String>()).unwrap()
}

fn seq<const N: usize>(start: u8) -> [u8; N] {
    std::array::from_fn(|i| start.wrapping_add(i as u8))
}

fn rnd<const N: usize>(rng: &mut StdRng) -> [u8; N] {
    let mut out = [0; N];
    rng.fill_bytes(&mut out);
    out
}

fn scaled(n: u64) -> u64 {
    let scale = std::env::var("YAPSTACK_PAIRING_SCALE")
        .ok()
        .map_or(1, |s| s.parse::<u64>().expect("a whole number"));
    n * scale
}

/// X25519 public key, by asking the library to use `private` as an ephemeral key.
fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Builder::new("Noise_NN_25519_ChaChaPoly_SHA256".parse().unwrap())
        .fixed_ephemeral_key_for_testing_only(private)
        .build_initiator()
        .unwrap()
        .write_message(&[], &mut out)
        .unwrap();
    out
}

fn identity(label: &str) -> DeviceIdentity<'_> {
    static SEED: [u8; 32] = {
        let mut s = [0u8; 32];
        let mut i = 0;
        while i < 32 {
            s[i] = 0x20 + i as u8;
            i += 1;
        }
        s
    };
    DeviceIdentity {
        client_id: [0x22; 16],
        signing_seed: &SEED,
        label,
        platform: "ios",
    }
}

fn grant() -> Grant {
    Grant {
        tenant_id: [0x11; 16],
        email: "user@example.com".into(),
        vault_key: Zeroizing::new(seq(0x10)),
        vault_key_epoch: 0,
        salt_enc: seq(0x90),
        roster_counter: 7,
        roster_fingerprint: "ABCDEFGHIJKLMNOP".into(),
    }
}

/// T with every random value fixed.
fn trusted(rng: &mut StdRng) -> TrustedWaiting {
    let private = rnd(rng);
    let mut t = TrustedWaiting::with(
        URL,
        rnd(rng),
        x25519_public(&private),
        Zeroizing::new(private),
        Zeroizing::new(rnd(rng)),
        Zeroizing::new(rnd(rng)),
    )
    .ok()
    .unwrap();
    t.ephemeral = Some(rnd(rng));
    t
}

fn new_device(code: &PairingCode, rng: &mut StdRng) -> (Vec<u8>, NewWaiting) {
    let ephemeral = rnd::<32>(rng);
    start_with_ephemeral(code, &ephemeral)
}

fn start_with_ephemeral(code: &PairingCode, ephemeral: &[u8; 32]) -> (Vec<u8>, NewWaiting) {
    // `start_with` takes any lifetime, so the key has to outlive every builder.
    let ephemeral: &'static [u8; 32] = Box::leak(Box::new(*ephemeral));
    NewWaiting::start_with(code, |b| b.fixed_ephemeral_key_for_testing_only(ephemeral))
        .ok()
        .unwrap()
}

/// Every message of one honest session, with the state that reads each of them.
struct Session {
    m1: Vec<u8>,
    m2: Vec<u8>,
    m3: Vec<u8>,
    m4: Vec<u8>,
    m5: Vec<u8>,
    m6: Vec<u8>,
}

/// Which message a hostile party replaces, and the reader's verdict on the replacement.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Msg {
    M1,
    M2,
    M3,
    M4,
    M5,
    M6,
}
const ALL: [Msg; 6] = [Msg::M1, Msg::M2, Msg::M3, Msg::M4, Msg::M5, Msg::M6];

/// Run the same honest session as always, but let `swap` change `target` on its way.
/// `Ok` means both sides finished.
fn run(target: Option<Msg>, swap: &dyn Fn(&Session) -> Vec<u8>) -> Result<Session, PairError> {
    let mut rng = StdRng::seed_from_u64(1);
    let mut s = Session {
        m1: vec![],
        m2: vec![],
        m3: vec![],
        m4: vec![],
        m5: vec![],
        m6: vec![],
    };
    let on_wire = |m: Msg, s: &Session, honest: &[u8]| {
        if target == Some(m) {
            swap(s)
        } else {
            honest.to_vec()
        }
    };
    let t = trusted(&mut rng);
    let code = PairingCode::parse(&t.code().to_text())?;
    let (m1, n) = new_device(&code, &mut rng);
    s.m1 = m1;
    let (m2, t) = t.read_hello(&on_wire(Msg::M1, &s, &s.m1))?;
    s.m2 = m2;
    let (m3, n) = n.read_commitment_with(
        &on_wire(Msg::M2, &s, &s.m2),
        &identity("Test phone"),
        Zeroizing::new(rnd(&mut rng)),
    )?;
    s.m3 = m3;
    let t = t.read_device(&on_wire(Msg::M3, &s, &s.m3))?;
    let (m4, t) = t.reveal()?;
    s.m4 = m4;
    let n = n.read_reveal(&on_wire(Msg::M4, &s, &s.m4))?;
    let t = t.compare(&TypedDigits::parse(n.digits()).unwrap())?;
    let (m5, t) = t.grant(&grant())?;
    s.m5 = m5;
    let GrantReply::Granted(n) = n.read_grant(&on_wire(Msg::M5, &s, &s.m5))? else {
        panic!("a grant was sent");
    };
    let (m6, got) = n.finish()?;
    assert_eq!(got.vault_key.as_slice(), grant().vault_key.as_slice());
    s.m6 = m6;
    t.read_done(&on_wire(Msg::M6, &s, &s.m6))?;
    Ok(s)
}

impl Session {
    fn get(&self, m: Msg) -> &[u8] {
        match m {
            Msg::M1 => &self.m1,
            Msg::M2 => &self.m2,
            Msg::M3 => &self.m3,
            Msg::M4 => &self.m4,
            Msg::M5 => &self.m5,
            Msg::M6 => &self.m6,
        }
    }
}

// --------------------------------------------------------------------------- vectors

/// §15.14, byte for byte.
#[test]
fn spec_vectors() {
    let private: [u8; 32] = seq(0x00);
    let public = hx("8f40c5adb68f25624ae5b214ea767a6ec94d829d3d7b5e1ad1ba6f3e2138285f");
    assert_eq!(x25519_public(&private).to_vec(), public);
    let mut t = TrustedWaiting::with(
        URL,
        seq(0xa0),
        public.try_into().unwrap(),
        Zeroizing::new(private),
        Zeroizing::new(seq(0x40)),
        Zeroizing::new(seq(0xc0)),
    )
    .ok()
    .unwrap();
    t.ephemeral = Some(seq(0x80));

    let text = t.code().to_text();
    let code_bytes = hx(
        "00000001010000001968747470733a2f2f72656c61792e6578616d706c652e636f6d0000
         0010a0a1a2a3a4a5a6a7a8a9aaabacadaeaf000000208f40c5adb68f25624ae5b214ea76
         7a6ec94d829d3d7b5e1ad1ba6f3e2138285f00000020404142434445464748494a4b4c4d
         4e4f505152535455565758595a5b5c5d5e5f",
    );
    assert_eq!(*text, code_text(&code_bytes));
    let code = PairingCode::parse(&text).ok().unwrap();
    assert_eq!(
        code.prologue(),
        hx(
            "00000019796170737461636b2e706169722e70726f6c6f6775652e763100000001010000
             001968747470733a2f2f72656c61792e6578616d706c652e636f6d00000010a0a1a2a3a4
             a5a6a7a8a9aaabacadaeaf"
        )
    );

    let (m1, n) = start_with_ephemeral(&code, &seq(0x60));
    assert_eq!(
        m1,
        hx(
            "675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f1a3df968
             f0b4b045d22f8387d75d5436"
        )
    );
    let (m2, t) = t.read_hello(&m1).ok().unwrap();
    assert_eq!(
        m2,
        hx(
            "493e82fc74464a59268817623d2053c5eb8e2cc4a988b4fee179ec6b010d531ded10a85e
             6980da79859ec1eebdc4eb721ba5cf28cdd6228a8cdfbf5c77e37a0cc28762c8f07f0d34
             2e109412174d8eb0"
        )
    );
    let (m3, n) = n
        .read_commitment_with(&m2, &identity("Test phone"), Zeroizing::new(seq(0xe0)))
        .ok()
        .unwrap();
    assert_eq!(
        m3,
        hx(
            "3c52c47bd594c708eb7bcef9c476f651dd5a704477fb8dcf5e499db76c81baec8a5bdd9b
             d112a69946a7fba942131c43de5ecb5b3a284dc9a204f120d2035df37b9c00b3e8f0d00a
             c3cb27f4c4ef1bfb42ebee95cbf30d8a2ff90f198c0cbd85769e2af37b47948985c46eaa
             f08d34c2cf082ed1b55ac61e097bad4a4ad728bfecd7d85de64e822193b7b47236269453
             c9a8634fcf09b25ecaabcec6748d81dee60e7bd28f386357f21192bd84b777f229d30377
             373a0535f9a22465779240095e841a8c434693ae8a21"
        )
    );
    let t = t.read_device(&m3).ok().unwrap();
    let device_public = hx("29acbae141bccaf0b22e1a94d34d0bc7361e526d0bfe12c89794bc9322966dd7");
    assert_eq!(t.identity().0, &[0x22; 16]);
    assert_eq!(t.identity().1.to_vec(), device_public);
    let (m4, t) = t.reveal().ok().unwrap();
    assert_eq!(
        m4,
        hx(
            "d04e9369e4b85d679cb723b6b97a219d4f43063d134ff9ddad99c7174975f839d72d5174
             742009055f842f2c4abc63b48b92cb2b6eb7c42515"
        )
    );
    let n = n.read_reveal(&m4).ok().unwrap();
    assert_eq!(n.digits(), "1735");
    let t = t
        .compare(&TypedDigits::parse("1735").unwrap())
        .ok()
        .unwrap();
    assert_eq!(t.device().label, "Test phone");

    let enrol = hx(
        "401644283c7c6ec0da6a7999fe8504d4065db7407558451e281a77591c1a9cc4766a5fe7
         a8e55efa282a3c7e205f462d88dcb779190bbce9994612f5e4ad5500",
    );
    let proof = t.enrol_proof(&seq(0x50), &[0x33; 16], &[0x11; 16], 7);
    assert_eq!(proof.to_vec(), enrol);

    let (m5, t) = t.grant(&grant()).ok().unwrap();
    assert_eq!(
        m5,
        hx(
            "ed230806801f31747a136b5e7e799a77aad65ac0f008ff739dc64773af4a367dbb80df00
             18c2223f64fd1734f29b9ab7676c51d22525164c3eb157a0c68e763b93a94f6b187e1033
             393c69e582fe67790631839c14710371a7b015c1ec37cf81109490bafcb1b1738056925a
             37cb9bcd47c43f7af6ace5cd08262e5b7e3e03c9da06bf3d609e54aa56420479b8343572
             0cfa5fac288a07d28d02a0b66c5667c704b2"
        )
    );
    let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
        panic!("a grant was sent");
    };
    let signin = hx(
        "1bc32e5a691bf1d1bb08539666e845c89f9166d15d95d60fbc0ec7a372160e3df3c43808
         bf8ad5e1e1d3c7f4cbd1cd2548eece803baae3fce98dc14cff399d0f",
    );
    assert_eq!(n.signin_proof(&seq(0x30)).to_vec(), signin);
    let (m6, _) = n.finish().ok().unwrap();
    assert_eq!(m6, hx("b9458be1e38eaaa1748afeb6ec97f7945353176173"));
    assert_eq!(t.read_done(&m6), Ok(()));
}

// ------------------------------------------------------------------------------ code

fn code_text(bytes: &[u8]) -> String {
    use base64::Engine as _;
    format!(
        "YAPSTACK-PAIR-1.{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    )
}

fn code_error(text: &str) -> Option<PairError> {
    PairingCode::parse(text).err()
}

#[test]
fn code_parsing_is_strict() {
    let good = |url: &[u8]| lp(&[&[1], url, &[2; 16], &[3; 32], &[4; 32]]);
    assert_eq!(code_error(&code_text(&good(URL.as_bytes()))), None);

    let malformed = Some(PairError::MalformedCode);
    let fields: [(&str, Vec<u8>); 12] = [
        ("empty", vec![]),
        (
            "short session id",
            lp(&[&[1], URL.as_bytes(), &[2; 15], &[3; 32], &[4; 32]]),
        ),
        (
            "long session id",
            lp(&[&[1], URL.as_bytes(), &[2; 17], &[3; 32], &[4; 32]]),
        ),
        (
            "short key",
            lp(&[&[1], URL.as_bytes(), &[2; 16], &[3; 31], &[4; 32]]),
        ),
        (
            "short secret",
            lp(&[&[1], URL.as_bytes(), &[2; 16], &[3; 32], &[4; 31]]),
        ),
        (
            "long version",
            lp(&[&[1, 1], URL.as_bytes(), &[2; 16], &[3; 32], &[4; 32]]),
        ),
        (
            "missing secret",
            lp(&[&[1], URL.as_bytes(), &[2; 16], &[3; 32]]),
        ),
        (
            "extra field",
            lp(&[&[1], URL.as_bytes(), &[2; 16], &[3; 32], &[4; 32], &[]]),
        ),
        ("extra byte", [good(URL.as_bytes()), vec![0]].concat()),
        ("huge length", vec![0xff; 4]),
        (
            "length past the end",
            [&[0, 0, 0, 1, 1][..], &[0, 0, 0, 200, b'h']].concat(),
        ),
        ("not UTF-8", good(b"https://\xff")),
    ];
    for (why, bytes) in fields {
        assert_eq!(code_error(&code_text(&bytes)), malformed, "{why}");
    }
    let long = format!("https://{}", "a".repeat(248));
    for url in [
        "",
        "relay.example.com",
        "ftp://relay",
        "https://",
        "https:///x",
        "https://a b",
        "https://relay/",
        "https://relay\n",
        "https://r\u{e9}lay",
        &long,
        "HTTPS://relay",
    ] {
        assert_eq!(
            code_error(&code_text(&good(url.as_bytes()))),
            malformed,
            "{url:?}"
        );
        assert!(TrustedWaiting::start(url).is_err(), "{url:?}");
    }
    assert_eq!(code_error(&code_text(&good(&long.as_bytes()[..255]))), None);
    assert_eq!(
        code_error(&code_text(&good(b"http://192.168.1.9:8080"))),
        None
    );

    let text = code_text(&good(URL.as_bytes()));
    for bad in [
        format!(" {text}"),
        format!("{text}\n"),
        format!("{text}="),
        text.to_lowercase(),
        text.replace("YAPSTACK-PAIR-1.", ""),
        format!("https://relay/{text}"),
        "YAPSTACK-PAIR-1.".into(),
        format!("YAPSTACK-PAIR-1.{}", "A".repeat(100_000)),
    ] {
        assert_eq!(code_error(&bad), malformed, "{:.40}", bad);
    }
}

#[test]
fn a_newer_code_is_reported_as_newer() {
    let newer = Some(PairError::UnsupportedVersion);
    assert_eq!(code_error("YAPSTACK-PAIR-2.anything"), newer);
    assert_eq!(code_error(&code_text(&lp(&[&[2], b"new layout"]))), newer);
}

/// Base64 that differs only in unused bits would give one code two texts.
#[test]
fn a_code_has_one_text() {
    let text = code_text(&lp(&[&[1], b"https://r", &[2; 16], &[3; 32], &[4; 32]]));
    let last = text.chars().last().unwrap();
    let mut accepted = 0;
    for c in ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(['-', '_'])
    {
        let other = format!("{}{c}", &text[..text.len() - 1]);
        if let Ok(code) = PairingCode::parse(&other) {
            assert_eq!(*code.to_text(), other);
            accepted += u32::from(c == last);
        }
    }
    assert_eq!(accepted, 1);
}

#[test]
fn every_code_is_new() {
    let (a, b) = (
        TrustedWaiting::start(URL).ok().unwrap(),
        TrustedWaiting::start(URL).ok().unwrap(),
    );
    assert_ne!(a.code().session_id(), b.code().session_id());
    assert_ne!(a.code().trusted_public, b.code().trusted_public);
    assert_ne!(*a.code().secret, *b.code().secret);
}

// --------------------------------------------------------------------------- channel

/// The production entry points, with real randomness and both directions of refusal.
#[test]
fn an_honest_session_with_system_randomness() {
    for refuse in [false, true] {
        let t = TrustedWaiting::start(URL).ok().unwrap();
        let code = PairingCode::parse(&t.code().to_text()).ok().unwrap();
        let (m1, n) = NewWaiting::start(&code).ok().unwrap();
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let (m3, n) = n.read_commitment(&m2, &identity("A")).ok().unwrap();
        let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
        let n = n.read_reveal(&m4).ok().unwrap();
        let t = t
            .compare(&TypedDigits::parse(n.digits()).unwrap())
            .ok()
            .unwrap();
        if refuse {
            let m5 = t.refuse(Refusal::OtherAccount).unwrap();
            assert!(matches!(
                n.read_grant(&m5),
                Ok(GrantReply::Refused(Refusal::OtherAccount))
            ));
        } else {
            let (m5, t) = t.grant(&grant()).ok().unwrap();
            let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
                panic!("a grant was sent");
            };
            assert_eq!(t.read_done(&n.finish().ok().unwrap().0), Ok(()));
        }
    }
}

/// PC1 and PC2: without the code, or with any field of it changed, M1 fails on T.
#[test]
fn pc1_pc2_a_wrong_or_edited_code_fails_at_the_first_message() {
    type Edit = fn(&mut [Vec<u8>; 4]);
    let edits: [(&str, Edit); 4] = [
        ("address", |f| f[0] = b"https://relay.example.org".to_vec()),
        ("session id", |f| f[1][0] ^= 1),
        ("public key", |f| f[2][0] ^= 1),
        ("secret", |f| f[3][31] ^= 1),
    ];
    let mut rng = StdRng::seed_from_u64(2);
    for (what, edit) in edits {
        let t = trusted(&mut rng);
        let c = t.code();
        let mut f = [
            c.relay_url().as_bytes().to_vec(),
            c.session_id().to_vec(),
            c.trusted_public.to_vec(),
            c.secret.to_vec(),
        ];
        edit(&mut f);
        let edited = code_text(&lp(&[&[1], &f[0], &f[1], &f[2], &f[3]]));
        let (m1, _) = new_device(&PairingCode::parse(&edited).ok().unwrap(), &mut rng);
        assert_eq!(
            t.read_hello(&m1).err(),
            Some(PairError::BadMessage),
            "{what}"
        );
    }
    // Nothing but noise, and an M1 made for another session.
    let other = trusted(&mut rng);
    let (other_m1, _) = new_device(other.code(), &mut rng);
    for m1 in [rnd::<48>(&mut rng).to_vec(), other_m1] {
        let t = trusted(&mut rng);
        assert_eq!(t.read_hello(&m1).err(), Some(PairError::BadMessage));
    }
}

/// N also refuses a T that has the secret but not the private key.
#[test]
fn n_refuses_a_peer_without_the_private_key() {
    let mut rng = StdRng::seed_from_u64(3);
    let t = trusted(&mut rng);
    let (_, n) = new_device(t.code(), &mut rng);
    // It can't even read M1, so the best it can do is answer with its own handshake.
    let private = rnd::<32>(&mut rng);
    let mut own = TrustedWaiting::with(
        URL,
        *t.code().session_id(),
        x25519_public(&private),
        Zeroizing::new(private),
        Zeroizing::new(*t.code().secret),
        Zeroizing::new(rnd(&mut rng)),
    )
    .ok()
    .unwrap();
    own.ephemeral = Some(rnd(&mut rng));
    let (own_m1, _) = new_device(own.code(), &mut rng);
    let (m2, _) = own.read_hello(&own_m1).ok().unwrap();
    assert_eq!(
        n.read_commitment(&m2, &identity("A")).err(),
        Some(PairError::BadMessage)
    );
}

/// PC4: someone who recorded everything and later has every X25519 private key, but not the
/// code secret, still can't read the channel.
#[test]
fn pc4_the_channel_needs_the_code_secret() {
    let (t_key, t_eph, n_eph) = (seq::<32>(0x00), seq::<32>(0x80), seq::<32>(0x60));
    let side = |secret: u8| {
        let mut t = TrustedWaiting::with(
            URL,
            seq(0xa0),
            x25519_public(&t_key),
            Zeroizing::new(t_key),
            Zeroizing::new(seq(secret)),
            Zeroizing::new(seq(0xc0)),
        )
        .ok()
        .unwrap();
        t.ephemeral = Some(t_eph);
        let (m1, n) = start_with_ephemeral(t.code(), &n_eph);
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let (m3, n) = n
            .read_commitment_with(&m2, &identity("A"), Zeroizing::new(seq(0xe0)))
            .ok()
            .unwrap();
        (m3, t, n)
    };
    let (recorded, t, n) = side(0x40);
    let (other_m3, attacker_t, attacker_n) = side(0x41);
    assert_ne!(recorded, other_m3, "M3 depends on the secret");
    assert_eq!(
        attacker_t.read_device(&recorded).err(),
        Some(PairError::BadMessage)
    );
    let (m4, _) = t
        .read_device(&recorded)
        .ok()
        .unwrap()
        .reveal()
        .ok()
        .unwrap();
    assert_eq!(
        attacker_n.read_reveal(&m4).err(),
        Some(PairError::BadMessage)
    );
    assert!(
        n.read_reveal(&m4).is_ok(),
        "the real N reads the same message"
    );
}

/// Flip every byte, cut at every length, and add a byte, for every message.
#[test]
fn every_changed_message_ends_the_session() {
    let honest = run(None, &|_| unreachable!()).ok().unwrap();
    for m in ALL {
        let len = honest.get(m).len();
        for i in 0..len {
            let flipped = run(Some(m), &|s| {
                let mut b = s.get(m).to_vec();
                b[i] ^= 1 << (i % 8);
                b
            });
            assert_eq!(flipped.err(), Some(PairError::BadMessage), "{m:?} byte {i}");
            let cut = run(Some(m), &|s| s.get(m)[..i].to_vec());
            assert_eq!(cut.err(), Some(PairError::BadMessage), "{m:?} cut at {i}");
        }
        for extra in [1, 16, 4_096, 70_000] {
            let long = run(Some(m), &|s| [s.get(m), &vec![0; extra]].concat());
            assert_eq!(
                long.err(),
                Some(PairError::BadMessage),
                "{m:?} plus {extra}"
            );
        }
    }
}

/// No message is accepted in place of another, including one already used.
#[test]
fn a_message_out_of_order_ends_the_session() {
    let honest = run(None, &|_| unreachable!()).ok().unwrap();
    for (i, target) in ALL.into_iter().enumerate() {
        for other in ALL.into_iter().filter(|o| *o != target) {
            let sent = honest.get(other).to_vec();
            let result = run(Some(target), &|_| sent.clone());
            assert_eq!(
                result.err(),
                Some(PairError::BadMessage),
                "{other:?} as message {i}"
            );
        }
    }
}

// ----------------------------------------------- a peer that holds the code but cheats

/// A raw channel, for sending whatever a dishonest holder of the code likes.
struct Raw(TransportState);

fn raw_responder(code: &PairingCode, private: &[u8; 32], rng: &mut StdRng) -> HandshakeState {
    Builder::new(NOISE.parse().unwrap())
        .local_private_key(private)
        .unwrap()
        .psk(0, &code.secret)
        .unwrap()
        .prologue(&code.prologue())
        .unwrap()
        .fixed_ephemeral_key_for_testing_only(&rnd::<32>(rng))
        .build_responder()
        .unwrap()
}

impl Raw {
    fn seal(&mut self, plaintext: &[u8]) -> Vec<u8> {
        let mut out = vec![0; plaintext.len() + 16];
        self.0.write_message(plaintext, &mut out).unwrap();
        out
    }

    fn open(&mut self, message: &[u8]) -> Vec<u8> {
        let mut out = vec![0; message.len()];
        let len = self.0.read_message(message, &mut out).unwrap();
        out.truncate(len);
        out
    }

    /// A dishonest T, up to and including M3.
    fn as_trusted(
        committed: &[u8; 32],
        rng: &mut StdRng,
    ) -> (Self, NewCommitted, [u8; 32], Vec<u8>) {
        let private = rnd(rng);
        let code = PairingCode::new(
            URL,
            rnd(rng),
            x25519_public(&private),
            Zeroizing::new(rnd(rng)),
        )
        .ok()
        .unwrap();
        let (m1, n) = new_device(&code, rng);
        let mut state = raw_responder(&code, &private, rng);
        state.read_message(&m1, &mut []).unwrap();
        let mut m2 = [0; 80];
        state.write_message(committed, &mut m2).unwrap();
        let hash = state.get_handshake_hash().try_into().unwrap();
        let (m3, n) = n
            .read_commitment_with(&m2, &identity("A"), Zeroizing::new(rnd(rng)))
            .ok()
            .unwrap();
        let mut raw = Self(state.into_transport_mode().unwrap());
        let plain = raw.open(&m3);
        (raw, n, hash, plain)
    }

    /// A dishonest N that has T's real code, up to M2.
    fn as_new(t: TrustedWaiting, rng: &mut StdRng) -> (Self, TrustedGreeted, [u8; 32], [u8; 32]) {
        let ephemeral = rnd::<32>(rng);
        let mut state = Builder::new(NOISE.parse().unwrap())
            .remote_public_key(&t.code().trusted_public)
            .unwrap()
            .psk(0, &t.code().secret)
            .unwrap()
            .prologue(&t.code().prologue())
            .unwrap()
            .fixed_ephemeral_key_for_testing_only(&ephemeral)
            .build_initiator()
            .unwrap();
        let mut m1 = [0; 48];
        state.write_message(&[], &mut m1).unwrap();
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let mut committed = [0; 32];
        state.read_message(&m2, &mut committed).unwrap();
        let hash = state.get_handshake_hash().try_into().unwrap();
        (
            Self(state.into_transport_mode().unwrap()),
            t,
            hash,
            committed,
        )
    }
}

fn commitment(nonce: &[u8; 32]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(lp(&[b"yapstack.pair.commit.v1", nonce])).into()
}

fn digits(hash: &[u8; 32], trusted: &[u8; 32], new: &[u8; 32]) -> u64 {
    let okm =
        crate::hkdf::extract_expand(hash, &lp(&[trusted, new]), b"yapstack.pair.digits.v1", 8);
    u64::from_be_bytes(okm.try_into().unwrap()) % 10_000
}

#[test]
fn a_changed_reveal_is_refused_and_shows_no_digits() {
    let mut rng = StdRng::seed_from_u64(4);
    let honest = rnd(&mut rng);
    let (mut raw, n, ..) = Raw::as_trusted(&commitment(&honest), &mut rng);
    let mut changed = honest;
    changed[0] ^= 1;
    let m4 = raw.seal(&wire::encode_reveal(&changed));
    assert_eq!(n.read_reveal(&m4).err(), Some(PairError::Commitment));

    let (mut raw, n, ..) = Raw::as_trusted(&commitment(&honest), &mut rng);
    let m4 = raw.seal(&wire::encode_reveal(&honest));
    assert!(
        n.read_reveal(&m4).is_ok(),
        "the committed value is accepted"
    );
}

fn signed_device(hash: &[u8; 32], label: &str, rng: &mut StdRng) -> DeviceMessage {
    use ed25519_dalek::{Signer, SigningKey};
    let key = SigningKey::from_bytes(&rnd(rng));
    let public_key = key.verifying_key().to_bytes();
    let signed = proofs::device_message(hash, &[9; 16], &public_key, label, "macos");
    DeviceMessage {
        nonce: Zeroizing::new(rnd(rng)),
        client_id: [9; 16],
        public_key,
        label: label.into(),
        platform: "macos".into(),
        signature: key.sign(&signed).to_bytes(),
    }
}

/// Both handshake payloads have one valid length, even from someone who holds the code.
#[test]
fn a_handshake_message_with_another_payload_length_is_refused() {
    let mut rng = StdRng::seed_from_u64(14);
    for (len, accepted) in [(31, false), (32, true), (33, false)] {
        let private = rnd(&mut rng);
        let code = PairingCode::new(
            URL,
            rnd(&mut rng),
            x25519_public(&private),
            Zeroizing::new(rnd(&mut rng)),
        )
        .ok()
        .unwrap();
        let (m1, n) = new_device(&code, &mut rng);
        let mut state = raw_responder(&code, &private, &mut rng);
        state.read_message(&m1, &mut []).unwrap();
        let mut m2 = vec![0; 48 + len];
        state.write_message(&vec![7; len], &mut m2).unwrap();
        let read = n.read_commitment(&m2, &identity("A"));
        assert_eq!(read.is_ok(), accepted, "{len}");
    }
}

/// M3 has to be signed by the key it names, over this session and these exact fields.
#[test]
fn t_refuses_a_device_it_cannot_verify() {
    type Edit = fn(&mut DeviceMessage);
    let edits: [(&str, bool, Edit); 6] = [
        ("unchanged", true, |_| ()),
        ("client id", false, |m| m.client_id[0] ^= 1),
        ("key", false, |m| m.public_key = seq(0x77)),
        ("label", false, |m| m.label.push('x')),
        ("platform", false, |m| m.platform.push('x')),
        ("signature", false, |m| m.signature[0] ^= 1),
    ];
    let mut rng = StdRng::seed_from_u64(5);
    for (what, accepted, edit) in edits {
        let t = trusted(&mut rng);
        let (mut raw, t, hash, _) = Raw::as_new(t, &mut rng);
        let mut m = signed_device(&hash, "Desk", &mut rng);
        edit(&mut m);
        let m3 = raw.seal(&m.encode());
        assert_eq!(t.read_device(&m3).is_ok(), accepted, "{what}");
    }
    // A signature made in another session.
    let t = trusted(&mut rng);
    let (mut raw, t, ..) = Raw::as_new(t, &mut rng);
    let m3 = raw.seal(&signed_device(&[1; 32], "Desk", &mut rng).encode());
    assert_eq!(t.read_device(&m3).err(), Some(PairError::BadMessage));
}

#[test]
fn device_names_are_cut_on_n_and_cleaned_on_t() {
    let mut rng = StdRng::seed_from_u64(6);
    let name = |label: &str, rng: &mut StdRng| {
        let t = trusted(rng);
        let (m1, n) = new_device(t.code(), rng);
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let (m3, n) = n.read_commitment(&m2, &identity(label)).ok().unwrap();
        let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
        let n = n.read_reveal(&m4).ok().unwrap();
        let typed = TypedDigits::parse(n.digits()).unwrap();
        t.compare(&typed).ok().unwrap().device().label.clone()
    };
    assert_eq!(name(&"a".repeat(64), &mut rng), "a".repeat(64));
    assert_eq!(name(&"a".repeat(65), &mut rng), "a".repeat(64));
    // 63 bytes, then a three-byte character that would straddle the limit.
    assert_eq!(
        name(&format!("{}\u{20ac}", "a".repeat(63)), &mut rng),
        "a".repeat(63)
    );
    assert_eq!(name("", &mut rng), "");
    assert_eq!(name("a\nb\u{202e}c\u{2066}d\u{200f}", &mut rng), "abcd");

    let (mut raw, t, hash, _) = Raw::as_new(trusted(&mut rng), &mut rng);
    let m3 = raw.seal(&signed_device(&hash, &"a".repeat(65), &mut rng).encode());
    assert_eq!(t.read_device(&m3).err(), Some(PairError::BadMessage));
}

/// A holder of the code can send any plaintext, and an authentic one must still be strict.
#[test]
fn authentic_but_malformed_messages_are_refused() {
    let bad = Some(PairError::BadMessage);
    let plain = grant().encode().unwrap();
    let fields = |edit: &dyn Fn(&mut Vec<Vec<u8>>)| {
        let mut f: Vec<Vec<u8>> = vec![
            vec![5],
            vec![1],
            vec![0x11; 16],
            b"user@example.com".to_vec(),
            seq::<32>(0x10).to_vec(),
            0u32.to_be_bytes().to_vec(),
            seq::<16>(0x90).to_vec(),
            7u64.to_be_bytes().to_vec(),
            b"ABCDEFGHIJKLMNOP".to_vec(),
        ];
        edit(&mut f);
        GrantMessage::decode(&lp(&f.iter().map(Vec::as_slice).collect::<Vec<_>>())).err()
    };
    assert_eq!(fields(&|_| ()), None);
    for i in 0..9 {
        assert_eq!(fields(&|f| f[i].push(b'A')), bad, "field {i} too long");
        assert_eq!(fields(&|f| f[i].clear()), bad, "field {i} empty");
    }
    assert_eq!(fields(&|f| f.push(vec![])), bad, "extra field");
    assert_eq!(
        fields(&|f| f[3] = b"User@example.com".to_vec()),
        bad,
        "upper case"
    );
    assert_eq!(
        fields(&|f| f[8] = b"abcdefghijklmnop".to_vec()),
        bad,
        "not base32"
    );
    assert_eq!(
        fields(&|f| f[1] = vec![2]),
        Some(PairError::UnsupportedVersion)
    );
    assert_eq!(
        GrantMessage::decode(&[&plain[..], &[0]].concat()).err(),
        bad
    );
    for refusal in [
        &[&[7u8][..], &[2]][..],
        &[&[7], &[1], &[]],
        &[&[7]],
        &[&[6]],
    ] {
        assert_eq!(GrantMessage::decode(&lp(refusal)).err(), bad);
    }
    for reveal in [
        lp(&[&[4], &[0; 31]]),
        lp(&[&[3], &[0; 32]]),
        lp(&[&[4], &[0; 32], &[]]),
    ] {
        assert!(wire::decode_reveal(&reveal).is_none());
    }
    for done in [lp(&[&[6], &[]]), lp(&[&[5]]), vec![]] {
        assert!(wire::decode_done(&done).is_none());
    }
}

#[test]
fn the_grant_sends_the_email_in_lower_case_and_checks_its_input() {
    let round_trip = |g: &Grant| match GrantMessage::decode(&g.encode().unwrap()) {
        Ok(GrantMessage::Grant(g)) => g.email,
        _ => panic!("a grant was encoded"),
    };
    let mut g = grant();
    g.email = "User@Example.COM".into();
    assert_eq!(round_trip(&g), "user@example.com");
    for email in ["", "a\nb@example.com", &"a".repeat(255)] {
        g.email = email.into();
        assert_eq!(g.encode().err(), Some(PairError::InvalidInput));
    }
    let mut g = grant();
    g.roster_fingerprint = "ABCD EFGH IJKL MNOP".into();
    assert_eq!(g.encode().err(), Some(PairError::InvalidInput));
}

// ---------------------------------------------------------------------------- digits

#[test]
fn only_four_digits_count_as_a_try() {
    for text in [
        "",
        "173",
        "17350",
        "17 5",
        "173a",
        "-173",
        "\u{0661}735",
        "1735\n",
    ] {
        assert!(TypedDigits::parse(text).is_none(), "{text:?}");
    }
    assert!(TypedDigits::parse("0042").is_some());
}

/// The comparison half of PC6: all 9,999 wrong numbers, and a few through a whole session.
#[test]
fn every_wrong_number_is_refused() {
    let accepted: Vec<_> = (0..10_000)
        .map(|i| format!("{i:04}"))
        .filter(|text| TypedDigits::parse(text).unwrap().matches("0735"))
        .collect();
    assert_eq!(accepted, ["0735"]);

    let mut rng = StdRng::seed_from_u64(7);
    for wrong_by in [1, 10, 100, 1_000, 5_000] {
        let t = trusted(&mut rng);
        let (m1, n) = new_device(t.code(), &mut rng);
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let (m3, n) = n.read_commitment(&m2, &identity("A")).ok().unwrap();
        let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
        let right: u32 = n.read_reveal(&m4).ok().unwrap().digits().parse().unwrap();
        let wrong = TypedDigits::parse(&format!("{:04}", (right + wrong_by) % 10_000)).unwrap();
        assert_eq!(t.compare(&wrong).err(), Some(PairError::WrongDigits));
    }
}

#[test]
fn proofs_are_bound_to_every_field() {
    use ed25519_dalek::SigningKey;
    let public = |seed: &[u8; 32]| SigningKey::from_bytes(seed).verifying_key().to_bytes();
    let approver = seq::<32>(0x50);
    let enrol = EnrolClaim {
        tenant_id: &[1; 16],
        approver_client_id: &[2; 16],
        client_id: &[3; 16],
        public_key: &[4; 32],
        roster_counter: 7,
    };
    let proof = enrol.sign(&SigningKey::from_bytes(&approver));
    let ok = |claim: &EnrolClaim<'_>| verify_enrol_proof(&public(&approver), claim, &proof).is_ok();
    assert!(ok(&enrol));
    assert!(!ok(&EnrolClaim {
        tenant_id: &[9; 16],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        approver_client_id: &[9; 16],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        client_id: &[9; 16],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        public_key: &[9; 32],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        roster_counter: 8,
        ..enrol
    }));
    assert!(verify_enrol_proof(&public(&seq(0x51)), &enrol, &proof).is_err());

    let device = seq::<32>(0x20);
    let (key, other_key) = (public(&device), public(&seq(0x21)));
    let signin = SigninClaim {
        nonce: &[5; 32],
        client_id: &[3; 16],
        public_key: &key,
        email: "user@example.com",
    };
    let proof = signin.sign(&SigningKey::from_bytes(&device));
    let ok = |claim: &SigninClaim<'_>| verify_signin_proof(claim, &proof).is_ok();
    assert!(ok(&signin));
    assert!(ok(&SigninClaim {
        email: "User@Example.com",
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        nonce: &[9; 32],
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        client_id: &[9; 16],
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        public_key: &other_key,
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        email: "other@example.com",
        ..signin
    }));
}

// ------------------------------------------------------------------- simulation, PC8

/// One attack on a replaced code: the attacker holds T's real code and gave N its own.
/// Returns true when the digits on N are the ones T expects. The attacker may finish either
/// side first, and when `commitment_checked` is false it may also pick `r_T` at the end.
fn attack(t_first: bool, commitment_checked: bool, modulus: u64, rng: &mut StdRng) -> bool {
    let toward_n = rnd(rng);
    let (mut raw_n, n, hash_n, m3) = Raw::as_trusted(&commitment(&toward_n), rng);
    let n_nonce = *DeviceMessage::decode(&m3).unwrap().nonce;

    let (mut raw_t, t, hash_t, _) = Raw::as_new(trusted(rng), rng);
    let mut m = signed_device(&hash_t, "A", rng);
    if !t_first {
        // It already knows what N will show, but T's value is still hidden.
        m.nonce = Zeroizing::new(n_nonce);
    }
    let sent_to_t = *m.nonce;
    let (m4, t) = t
        .read_device(&raw_t.seal(&m.encode()))
        .ok()
        .unwrap()
        .reveal()
        .ok()
        .unwrap();
    let t_nonce = *wire::decode_reveal(&raw_t.open(&m4)).unwrap();
    let expected = digits(&hash_t, &t_nonce, &sent_to_t);

    if !commitment_checked {
        return (0..20 * modulus)
            .any(|_| digits(&hash_n, &rnd(rng), &n_nonce) % modulus == expected % modulus);
    }
    let n = n
        .read_reveal(&raw_n.seal(&wire::encode_reveal(&toward_n)))
        .ok()
        .unwrap();
    let shown: u64 = n.digits().parse().unwrap();
    if modulus == 10_000 {
        // What the attack is for: the user types N's digits on T.
        let typed = TypedDigits::parse(n.digits()).unwrap();
        assert_eq!(t.compare(&typed).is_ok(), shown == expected);
    }
    shown % modulus == expected % modulus
}

/// An attacker between the two devices who forwards every honest value unchanged. Both sides
/// then hold the same two random values, and only the handshake hash tells them apart.
#[test]
fn pc8_forwarding_the_honest_values_does_not_match() {
    let mut rng = StdRng::seed_from_u64(15);
    let matched = (0..40)
        .filter(|_| {
            let (mut raw_t, t, hash_t, committed) = Raw::as_new(trusted(&mut rng), &mut rng);
            let (mut raw_n, n, _, m3) = Raw::as_trusted(&committed, &mut rng);
            let mut m = signed_device(&hash_t, "A", &mut rng);
            m.nonce = DeviceMessage::decode(&m3).unwrap().nonce;
            let t = t.read_device(&raw_t.seal(&m.encode())).ok().unwrap();
            let (m4, t) = t.reveal().ok().unwrap();
            let n = n.read_reveal(&raw_n.seal(&raw_t.open(&m4))).ok().unwrap();
            t.compare(&TypedDigits::parse(n.digits()).unwrap()).is_ok()
        })
        .count();
    assert_eq!(matched, 0);
}

fn assert_chance(wins: u64, runs: u64, p: f64) {
    let (mean, sd) = (runs as f64 * p, (runs as f64 * p * (1.0 - p)).sqrt());
    assert!(
        (wins as f64 - mean).abs() <= 5.0 * sd,
        "{wins} of {runs}, expected about {mean:.0}"
    );
}

/// Real sessions, with the digits cut to two so there are wins to count.
#[test]
fn pc8_a_replaced_code_wins_only_by_chance() {
    let mut rng = StdRng::seed_from_u64(8);
    let runs = scaled(300);
    for t_first in [true, false] {
        let wins = (0..runs)
            .filter(|_| attack(t_first, true, 100, &mut rng))
            .count() as u64;
        assert_chance(wins, runs, 0.01);
    }
}

/// The same attacker against a build that skips the commitment check wins nearly always,
/// so the test above can tell the difference.
#[test]
fn pc8_without_the_commitment_the_attack_works() {
    let mut rng = StdRng::seed_from_u64(9);
    let wins = (0..50)
        .filter(|_| attack(true, false, 100, &mut rng))
        .count();
    assert!(wins > 45, "{wins} of 50");
}

/// Four digits, with random hashes in place of handshakes, for one reading and for 60
/// different codes read while T waits in one session.
#[test]
fn pc8_four_digits_one_and_sixty_readings() {
    let mut rng = StdRng::seed_from_u64(10);
    let guess = |rng: &mut StdRng| digits(&rnd(rng), &rnd(rng), &rnd(rng));
    for (readings, runs) in [(1u64, scaled(10_000)), (60, scaled(200))] {
        let wins = (0..runs)
            .filter(|_| {
                let expected = guess(&mut rng);
                (0..readings)
                    .filter(|_| guess(&mut rng) == expected)
                    .count()
                    > 0
            })
            .count() as u64;
        assert_chance(wins, runs, 1.0 - 0.9999f64.powi(readings as i32));
    }
}

// ------------------------------------------------------------------------------ fuzz

/// Change a valid input the way a fuzzer would.
fn mutate(input: &[u8], rng: &mut StdRng) -> Vec<u8> {
    let mut b = input.to_vec();
    for _ in 0..rng.gen_range(1..4) {
        let at = rng.gen_range(0..=b.len());
        match rng.gen_range(0..6) {
            0 if at < b.len() => b[at] ^= 1 << rng.gen_range(0..8),
            1 if at < b.len() => b[at] = *[0, 1, 0x7f, 0xff].get(rng.gen_range(0..4)).unwrap(),
            2 => b.truncate(at),
            3 => b.insert(at, rng.gen()),
            4 if at < b.len() => {
                b.remove(at);
            }
            _ => {
                let from = rng.gen_range(0..=at);
                let copy = b[from..at].to_vec();
                b.splice(at..at, copy);
            }
        }
    }
    b
}

/// Whatever the parser accepts must be the one way to write that code.
#[test]
fn fuzz_code() {
    let mut rng = StdRng::seed_from_u64(11);
    let bytes = lp(&[&[1], URL.as_bytes(), &[2; 16], &[3; 32], &[4; 32]]);
    let mut accepted = 0;
    for _ in 0..scaled(20_000) {
        let text = if rng.gen() {
            code_text(&mutate(&bytes, &mut rng))
        } else {
            String::from_utf8_lossy(&mutate(code_text(&bytes).as_bytes(), &mut rng)).into_owned()
        };
        if let Ok(code) = PairingCode::parse(&text) {
            assert_eq!(*code.to_text(), text);
            accepted += 1;
        }
    }
    assert!(
        accepted > 100,
        "the fuzzer must reach the accepting path: {accepted}"
    );
}

/// The same for the plaintext of M3 to M6, which a holder of the code controls fully.
#[test]
fn fuzz_message_plaintexts() {
    let mut rng = StdRng::seed_from_u64(12);
    let seeds = [
        signed_device(&[0; 32], "Desk", &mut rng).encode().to_vec(),
        wire::encode_reveal(&[1; 32]).to_vec(),
        grant().encode().unwrap().to_vec(),
        Refusal::OtherAccount.encode(),
        wire::encode_done(),
    ];
    let mut accepted = 0;
    for i in 0..scaled(40_000) {
        let b = mutate(&seeds[i as usize % seeds.len()], &mut rng);
        if let Some(m) = DeviceMessage::decode(&b) {
            assert_eq!(*m.encode(), b);
            accepted += 1;
        }
        if let Some(nonce) = wire::decode_reveal(&b) {
            assert_eq!(*wire::encode_reveal(&nonce), b);
            accepted += 1;
        }
        match GrantMessage::decode(&b) {
            Ok(GrantMessage::Grant(g)) => {
                assert_eq!(*g.encode().unwrap(), b);
                accepted += 1;
            }
            Ok(GrantMessage::Refusal(r)) => assert_eq!(r.encode(), b),
            Err(_) => {}
        }
        if wire::decode_done(&b).is_some() {
            assert_eq!(wire::encode_done(), b);
        }
    }
    assert!(
        accepted > 100,
        "the fuzzer must reach the accepting path: {accepted}"
    );
}

/// Mutated and random ciphertext at every step of a real session.
#[test]
fn fuzz_ciphertexts() {
    let honest = run(None, &|_| unreachable!()).ok().unwrap();
    let mut rng = StdRng::seed_from_u64(13);
    for i in 0..scaled(300) {
        let m = ALL[i as usize % ALL.len()];
        let sent = if rng.gen_ratio(1, 4) {
            let mut b = vec![0; rng.gen_range(0..5_000)];
            rng.fill_bytes(&mut b);
            b
        } else {
            mutate(honest.get(m), &mut rng)
        };
        if sent != honest.get(m) {
            let result = run(Some(m), &|_| sent.clone());
            assert_eq!(result.err(), Some(PairError::BadMessage), "{m:?}");
        }
    }
}
