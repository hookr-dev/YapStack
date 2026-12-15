// SPDX-License-Identifier: AGPL-3.0-only
//! Tests for CRYPTO_SPEC §15.13 (claims PC1, PC2, PC4, the proofs in PC10 and the simulation half of PC8), the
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

fn relay() -> RelayAddress {
    RelayAddress::from_saved(URL).unwrap()
}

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
        roster_signature: roster_signature(),
    }
}

/// Stands for the signature on the roster T uploads. §7.2 covers the real one.
fn roster_signature() -> [u8; 64] {
    seq(0xd0)
}

fn roster_digest() -> [u8; 32] {
    seq(0xe0)
}

/// A device list on the relay.
struct List {
    signature: [u8; 64],
    members: Vec<([u8; 16], [u8; 32])>,
}

impl List {
    /// The list T signs: its own entry and the new device.
    fn with(device: &PairedDevice) -> Self {
        Self {
            signature: roster_signature(),
            members: vec![
                ([0x33; 16], [0x44; 32]),
                (device.client_id, device.public_key),
            ],
        }
    }

    /// What the app builds from the list the relay accepted: the entry comes from the list.
    fn accepted(&self, client_id: &[u8; 16]) -> Option<AcceptedRoster> {
        let (client_id, public_key) = *self.members.iter().find(|(id, _)| id == client_id)?;
        Some(AcceptedRoster {
            client_id,
            public_key,
            roster_signature: self.signature,
        })
    }
}

fn accepted(device: &PairedDevice) -> AcceptedRoster {
    List::with(device).accepted(&device.client_id).unwrap()
}

/// Sign for the roster, then send [`grant`] with `email` after `edit` changed the roster.
fn send_grant(
    mut t: TrustedMatched,
    email: &str,
    edit: impl FnOnce(&mut AcceptedRoster),
) -> Result<(Vec<u8>, TrustedGranted), PairError> {
    let _ = t.enrol_proof(
        &seq(0x50),
        &[0x33; 16],
        &[0x11; 16],
        &roster_digest(),
        &roster_signature(),
    );
    let mut roster = accepted(t.device());
    edit(&mut roster);
    t.grant(&roster, &account(email, &seq(0x10)))
}

fn account<'a>(email: &'a str, vault_key: &'a [u8; 32]) -> AccountToShare<'a> {
    AccountToShare {
        email,
        vault_key,
        vault_key_epoch: 0,
        salt_enc: seq(0x90),
    }
}

const EMAIL: &str = "user@example.com";

/// An honest session up to the matched digits.
fn matched(rng: &mut StdRng) -> (TrustedMatched, NewShowing) {
    let t = trusted(rng);
    let (m1, n) = new_device(t.code(), rng);
    let (m2, t) = t.read_hello(&m1).ok().unwrap();
    let (m3, n) = n.read_commitment(&m2, &identity("A")).ok().unwrap();
    let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
    let n = n.read_reveal(&m4).ok().unwrap();
    let typed = TypedDigits::parse(n.digits()).unwrap();
    (t.compare(&typed).ok().unwrap(), n)
}

/// T with every random value fixed.
fn trusted(rng: &mut StdRng) -> TrustedWaiting {
    let private = rnd(rng);
    let mut t = TrustedWaiting::with(
        relay(),
        rnd(rng),
        x25519_public(&private),
        Zeroizing::new(private),
        Zeroizing::new(rnd(rng)),
        Zeroizing::new(rnd(rng)),
    );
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
    let (m5, t) = send_grant(t, EMAIL, |_| ())?;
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

/// T with the fixed values of §15.14.
fn vector_code() -> TrustedWaiting {
    let private: [u8; 32] = seq(0x00);
    let public = hx("8f40c5adb68f25624ae5b214ea767a6ec94d829d3d7b5e1ad1ba6f3e2138285f");
    assert_eq!(x25519_public(&private).to_vec(), public);
    let mut t = TrustedWaiting::with(
        relay(),
        seq(0xa0),
        public.try_into().unwrap(),
        Zeroizing::new(private),
        Zeroizing::new(seq(0x40)),
        Zeroizing::new(seq(0xc0)),
    );
    t.ephemeral = Some(seq(0x80));
    t
}

/// §15.14, byte for byte.
#[test]
fn spec_vectors() {
    let t = vector_code();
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
    let mut t = t
        .compare(&TypedDigits::parse("1735").unwrap())
        .ok()
        .unwrap();
    assert_eq!(t.device().name, "Test phone");

    let enrol = hx(
        "31a34546250aaf04ce28a874c2865c7980649443a1981d4ae5ff5aed169e8302798ca457
         a908f8dcfe14ef6346d891fd56857e6c5578e99241f2169c40701103",
    );
    let proof = t.enrol_proof(
        &seq(0x50),
        &[0x33; 16],
        &[0x11; 16],
        &roster_digest(),
        &roster_signature(),
    );
    assert_eq!(proof.to_vec(), enrol);

    let roster = accepted(t.device());
    let (m5, t) = t.grant(&roster, &account(EMAIL, &seq(0x10))).ok().unwrap();
    assert_eq!(
        m5,
        hx(
            "ed230806801f31747a136b5e7e799a77aad65ac0f008ff739dc64773af4a367dbb80df00
             18c2223f64fd1734f29b9ab7676c51d22525164c3eb157a0c68e763b93a94f6b187e1033
             393c69e582fe67790631839c14710371a7b015c1ec37cf81109490bafcb1b1738056925a
             37cb9bcd47c43f7af6e4351cdaf5fa8ea8eedb1000cd22a2fd05f10df3e9a9d6159f90d5
             a94191a3b16f6cc4418b188e1405febb51882a6f81ccb9eb6be4449d0c400ac8584455c7
             e91af992862bacca7c3f0c6a8815fe9a7c71"
        )
    );
    let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
        panic!("a grant was sent");
    };
    let signin = hx(
        "330fe2e85592cd1d4718d4cb0ab8442fb8cb6cbcd96f446762f7bf591d4a9f6cd33feea3
         4f716e40ddf6bb5742cc59af17d7f97bf43315b3f4f107d55d5dcc07",
    );
    assert_eq!(n.signin_proof().to_vec(), signin);
    let (m6, _) = n.finish().ok().unwrap();
    assert_eq!(m6, hx("b9458be1e38eaaa1748afeb6ec97f7945353176173"));
    assert_eq!(t.read_done(&m6), Ok(()));
}

/// The refusal in §15.14: the same session, with M5 replaced.
#[test]
fn spec_refusal_vector() {
    let t = vector_code();
    let (m1, n) = start_with_ephemeral(t.code(), &seq(0x60));
    let (m2, t) = t.read_hello(&m1).ok().unwrap();
    let (m3, n) = n
        .read_commitment_with(&m2, &identity("Test phone"), Zeroizing::new(seq(0xe0)))
        .ok()
        .unwrap();
    let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
    let n = n.read_reveal(&m4).ok().unwrap();
    let t = t
        .compare(&TypedDigits::parse("1735").unwrap())
        .ok()
        .unwrap();
    let refusal = t.refuse(Refusal::OtherAccount).unwrap();
    assert_eq!(
        refusal,
        hx("ed230806821f31747a13c22d245d39a8232d2911788a111c9a9f")
    );
    let Ok(GrantReply::Refused(Refusal::OtherAccount)) = n.read_grant(&refusal) else {
        panic!("a refusal was sent");
    };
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
        "https://Relay.example.com",
        "https://relay:443",
        "https://relay.example.com@evil.example",
        "https://relay.example.com:x@evil.example/p",
        "https://@relay",
        "https://evil.example\\@relay.example.com",
        "https://relay\\",
        "https://relay/a/../b",
        "https://relay.",
        "https://relay//.",
        "https://relay/%61",
        "https://relay?",
        "https://evil.example?relay.example.com",
        "https://evil.example#relay.example.com",
        "https://relay/\u{202e}",
    ] {
        assert_eq!(
            code_error(&code_text(&good(url.as_bytes()))),
            malformed,
            "{url:?}"
        );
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

/// The addresses a desktop may have saved.
#[test]
fn a_saved_address_is_converted_or_explained() {
    for (saved, text, shown) in [
        (URL, URL, "relay.example.com"),
        (" HTTPS://Relay.Example.COM/ ", URL, "relay.example.com"),
        ("https://relay.example.com:443", URL, "relay.example.com"),
        (
            "https://r\u{e9}lay.example/Sync//",
            "https://xn--rlay-bpa.example/Sync",
            "xn--rlay-bpa.example/Sync",
        ),
        (
            "http://192.168.1.9:8080",
            "http://192.168.1.9:8080",
            "192.168.1.9:8080",
        ),
        ("http://[::1]:8080", "http://[::1]:8080", "[::1]:8080"),
        ("https://relay:80", "https://relay:80", "relay:80"),
        ("https://relay.example.com.", URL, "relay.example.com"),
        (
            "https://relay.example.com.:8443/Sync/",
            "https://relay.example.com:8443/Sync",
            "relay.example.com:8443/Sync",
        ),
        ("https://relay/a/../b/.", "https://relay/b", "relay/b"),
    ] {
        let address = RelayAddress::from_saved(saved).unwrap();
        assert_eq!((address.as_str(), address.shown()), (text, shown));
        assert_eq!(address.is_plain_http(), text.starts_with("http:"));
        let code = code_text(&lp(&[&[1], text.as_bytes(), &[2; 16], &[3; 32], &[4; 32]]));
        let code = PairingCode::parse(&code).ok().unwrap();
        assert!(*code.relay() == address, "{saved}");
    }
    let long = format!("https://relay/{}", "a".repeat(242));
    for (saved, problem) in [
        ("", AddressProblem::NotAnAddress),
        ("https://", AddressProblem::NotAnAddress),
        ("https://a b", AddressProblem::NotAnAddress),
        ("https://re\nlay", AddressProblem::NotAnAddress),
        ("https://relay\\x", AddressProblem::NotAnAddress),
        ("ftp://relay", AddressProblem::NotHttp),
        ("https://me@relay", AddressProblem::HasUserInfo),
        ("https://:pw@relay", AddressProblem::HasUserInfo),
        ("https://relay?", AddressProblem::HasQueryOrFragment),
        ("https://relay/#x", AddressProblem::HasQueryOrFragment),
        ("https://relay..", AddressProblem::NotAnAddress),
        ("https://.", AddressProblem::NotAnAddress),
        ("https://relay//.", AddressProblem::UnusualPath),
        ("https://relay/a//b", AddressProblem::UnusualPath),
        ("https://relay/%61", AddressProblem::UnusualPath),
        ("https://relay/\u{e9}", AddressProblem::UnusualPath),
        ("https://relay/a b", AddressProblem::UnusualPath),
        (&long, AddressProblem::TooLong),
    ] {
        let refused = RelayAddress::from_saved(saved).err();
        assert_eq!(refused, Some(problem), "{saved:?}");
    }
    assert!(RelayAddress::from_saved(&long[..255]).is_ok());
}

#[test]
fn addresses_that_mean_this_computer_are_recognised() {
    let this = |text: &str| RelayAddress::from_saved(text).unwrap().is_this_computer();
    for host in [
        "localhost",
        "LOCALHOST.",
        "relay.localhost",
        "127.0.0.1",
        "127.1",
        "127.9.9.9",
        "0.0.0.0",
        "[::1]",
        "[::]",
        "[::ffff:127.0.0.1]",
        "[::ffff:0.0.0.0]",
    ] {
        assert!(this(&format!("http://{host}:8080")), "{host}");
    }
    for host in [
        "relay.example.com",
        "localhost.example.com",
        "mylocalhost",
        "192.168.1.9",
        "[::ffff:192.168.1.9]",
        "[fd00::1]",
    ] {
        assert!(!this(&format!("http://{host}:8080")), "{host}");
    }
}

/// Every random value of the entry points the app calls, read from three sessions. The other
/// tests choose their own values, so only this one notices a draw that stopped working.
#[test]
fn every_random_value_is_drawn_again() {
    let mut rng = StdRng::seed_from_u64(16);
    let mut drawn: [Vec<[u8; 32]>; 7] = Default::default();
    for _ in 0..3 {
        // T: the code, then the commitment to r_T and T's ephemeral key from M2.
        let t = TrustedWaiting::start(relay()).ok().unwrap();
        let mut session_id = [0; 32];
        session_id[..16].copy_from_slice(t.code().session_id());
        drawn[0].push(session_id);
        drawn[1].push(t.code().trusted_public);
        drawn[2].push(*t.code().secret);
        let (_, _, _, committed) = Raw::as_new(t, &mut rng);
        drawn[3].push(committed);
        // M1 is fixed here, so M2's first 32 bytes change only with T's own key.
        let t = TrustedWaiting::with(
            relay(),
            seq(0xa0),
            x25519_public(&seq(0x00)),
            Zeroizing::new(seq(0x00)),
            Zeroizing::new(seq(0x40)),
            Zeroizing::new(seq(0xc0)),
        );
        let (m1, _) = start_with_ephemeral(t.code(), &seq(0x60));
        let (m2, _) = t.read_hello(&m1).ok().unwrap();
        drawn[4].push(m2[..32].try_into().unwrap());

        // N: its ephemeral key from M1, then r_N from M3.
        let private = seq(0x00);
        let code = PairingCode::new(
            relay(),
            seq(0xa0),
            x25519_public(&private),
            Zeroizing::new(seq(0x40)),
        );
        let mut state = raw_responder(&code, &private, &mut rng);
        let (m1, n) = NewWaiting::start(code).ok().unwrap();
        drawn[5].push(m1[..32].try_into().unwrap());
        state.read_message(&m1, &mut []).unwrap();
        let mut m2 = [0; 80];
        state.write_message(&[7; 32], &mut m2).unwrap();
        let (m3, _) = n.read_commitment(&m2, &identity("A")).ok().unwrap();
        let plain = Raw(state.into_transport_mode().unwrap()).open(&m3);
        drawn[6].push(*DeviceMessage::decode(&plain).unwrap().nonce);
    }
    let names = [
        "session id",
        "T's key",
        "code secret",
        "r_T",
        "T's ephemeral key",
        "N's ephemeral key",
        "r_N",
    ];
    for (what, v) in names.into_iter().zip(drawn) {
        assert!(v[0] != v[1] && v[1] != v[2] && v[0] != v[2], "{what}");
    }
}

// --------------------------------------------------------------------------- channel

/// The production entry points, with real randomness and both directions of refusal.
#[test]
fn an_honest_session_with_system_randomness() {
    for refuse in [false, true] {
        let t = TrustedWaiting::start(relay()).ok().unwrap();
        let code = PairingCode::parse(&t.code().to_text()).ok().unwrap();
        let (m1, n) = NewWaiting::start(code).ok().unwrap();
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
            let (m5, t) = send_grant(t, EMAIL, |_| ()).ok().unwrap();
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
            c.relay().as_str().as_bytes().to_vec(),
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
        relay(),
        *t.code().session_id(),
        x25519_public(&private),
        Zeroizing::new(private),
        Zeroizing::new(*t.code().secret),
        Zeroizing::new(rnd(&mut rng)),
    );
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
            relay(),
            seq(0xa0),
            x25519_public(&t_key),
            Zeroizing::new(t_key),
            Zeroizing::new(seq(secret)),
            Zeroizing::new(seq(0xc0)),
        );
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
            relay(),
            rnd(rng),
            x25519_public(&private),
            Zeroizing::new(rnd(rng)),
        );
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

    // Every byte of the commitment counts.
    for i in 0..32 {
        let mut other = commitment(&honest);
        other[i] ^= 1;
        let (mut raw, n, ..) = Raw::as_trusted(&other, &mut rng);
        let m4 = raw.seal(&wire::encode_reveal(&honest));
        let read = n.read_reveal(&m4).err();
        assert_eq!(read, Some(PairError::Commitment), "byte {i}");
    }

    let (mut raw, n, ..) = Raw::as_trusted(&commitment(&honest), &mut rng);
    let m4 = raw.seal(&wire::encode_reveal(&honest));
    assert!(
        n.read_reveal(&m4).is_ok(),
        "the committed value is accepted"
    );
}

fn signed_device(hash: &[u8; 32], label: &str, rng: &mut StdRng) -> DeviceMessage {
    signed_device_on(hash, label, "macos", rng)
}

fn signed_device_on(
    hash: &[u8; 32],
    label: &str,
    platform: &str,
    rng: &mut StdRng,
) -> DeviceMessage {
    use ed25519_dalek::{Signer, SigningKey};
    let key = SigningKey::from_bytes(&rnd(rng));
    let public_key = key.verifying_key().to_bytes();
    let signed = proofs::device_message(hash, &[9; 16], &public_key, label, platform);
    DeviceMessage {
        nonce: Zeroizing::new(rnd(rng)),
        client_id: [9; 16],
        public_key,
        label: label.into(),
        platform: platform.into(),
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
            relay(),
            rnd(&mut rng),
            x25519_public(&private),
            Zeroizing::new(rnd(&mut rng)),
        );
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

/// Neither side may send or accept a platform outside the limits.
#[test]
fn both_sides_check_the_platform() {
    let long = "a".repeat(33);
    let mut rng = StdRng::seed_from_u64(17);
    for (platform, ok) in [
        ("ios", true),
        (&long[..32], true),
        (&long, false),
        ("", false),
        ("i os", false),
        ("ios\n", false),
        ("\u{456}os", false),
    ] {
        let t = trusted(&mut rng);
        let (m1, n) = new_device(t.code(), &mut rng);
        let (m2, _) = t.read_hello(&m1).ok().unwrap();
        let id = DeviceIdentity {
            platform,
            ..identity("A")
        };
        let sent = n.read_commitment(&m2, &id).err();
        assert_eq!(sent, (!ok).then_some(PairError::InvalidInput), "{platform}");

        let (mut raw, t, hash, _) = Raw::as_new(trusted(&mut rng), &mut rng);
        let m = signed_device_on(&hash, "Desk", platform, &mut rng);
        let read = t.read_device(&raw.seal(&m.encode())).err();
        assert_eq!(read, (!ok).then_some(PairError::BadMessage), "{platform}");
    }
}

/// With a low-order key, loose Ed25519 checking accepts one signature for any message.
#[test]
fn signatures_are_checked_strictly() {
    use ed25519_dalek::{Signature, Verifier, VerifyingKey};
    let mut low_order = [0u8; 32];
    low_order[0] = 1;
    let mut signature = [0u8; 64];
    signature[0] = 1;
    let loose = VerifyingKey::from_bytes(&low_order).unwrap();
    assert!(loose
        .verify(b"any", &Signature::from_bytes(&signature))
        .is_ok());
    assert!(proofs::verify(&low_order, b"any", &signature).is_err());

    let mut rng = StdRng::seed_from_u64(18);
    let (mut raw, t, hash, _) = Raw::as_new(trusted(&mut rng), &mut rng);
    let mut m = signed_device(&hash, "Desk", &mut rng);
    (m.public_key, m.signature) = (low_order, signature);
    let read = t.read_device(&raw.seal(&m.encode()));
    assert_eq!(read.err(), Some(PairError::BadMessage));
}

/// The name on both screens is the same one, whatever the new device is called.
#[test]
fn both_devices_show_the_same_name() {
    let mut rng = StdRng::seed_from_u64(6);
    let name = |label: &str, rng: &mut StdRng| {
        let t = trusted(rng);
        let (m1, n) = new_device(t.code(), rng);
        let (m2, t) = t.read_hello(&m1).ok().unwrap();
        let (m3, n) = n.read_commitment(&m2, &identity(label)).ok().unwrap();
        let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
        let n = n.read_reveal(&m4).ok().unwrap();
        let shown = n.device_name().to_owned();
        let typed = TypedDigits::parse(n.digits()).unwrap();
        let t = t.compare(&typed).ok().unwrap();
        assert_eq!(t.device().name, shown, "{label:?}");
        let (m5, _) = send_grant(t, EMAIL, |_| ()).ok().unwrap();
        let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
            panic!("a grant was sent");
        };
        assert_eq!(n.device_name(), shown);
        shown
    };
    let a = |n| "a".repeat(n);
    assert_eq!(name(&a(64), &mut rng), a(64));
    assert_eq!(name(&a(65), &mut rng), a(64));
    // 63 bytes, then a three-byte character that would straddle the limit.
    assert_eq!(name(&format!("{}\u{20ac}", a(63)), &mut rng), a(63));
    assert_eq!(name("a\nb\u{202e}c\u{2066}d\u{200f}", &mut rng), "abcd");
    // Characters that get dropped don't use up the limit.
    assert_eq!(name(&format!("{}b", "\u{202e}".repeat(40)), &mut rng), "b");
    let family = "\u{1f468}\u{200d}\u{1f469}\u{fe0f}";
    assert_eq!(name(family, &mut rng), family, "joined emoji stay whole");
    for blank in [
        "",
        " ",
        "\n\t",
        "\u{202e}",
        "\u{200b}\u{feff}",
        "\u{3164}",
        "\u{2800}",
        "\u{e0041}",
        "\u{a0}\u{ad}",
    ] {
        assert_eq!(name(blank, &mut rng), "Unnamed device", "{blank:?}");
    }

    // An N that cleans nothing: T does.
    for (label, shown) in [("a\u{202e}b", "ab"), ("\u{202e}", "Unnamed device")] {
        let (mut raw, t, hash, committed) = Raw::as_new(trusted(&mut rng), &mut rng);
        let m = signed_device(&hash, label, &mut rng);
        let t = t.read_device(&raw.seal(&m.encode())).ok().unwrap();
        let (m4, t) = t.reveal().ok().unwrap();
        let r_t = wire::decode_reveal(&raw.open(&m4)).unwrap();
        assert_eq!(commitment(&r_t), committed);
        let typed = format!("{:04}", digits(&hash, &r_t, &m.nonce));
        let t = t
            .compare(&TypedDigits::parse(&typed).unwrap())
            .ok()
            .unwrap();
        assert_eq!(t.device().name, shown);
    }
    let (mut raw, t, hash, _) = Raw::as_new(trusted(&mut rng), &mut rng);
    let m3 = raw.seal(&signed_device(&hash, &a(65), &mut rng).encode());
    assert_eq!(t.read_device(&m3).err(), Some(PairError::BadMessage));
}

/// The grant names the roster T signed for this device, and only if the relay accepted that one.
#[test]
fn the_grant_needs_the_roster_that_was_signed_for_this_device() {
    type Edit = fn(&mut AcceptedRoster);
    let edits: [(&str, Edit); 3] = [
        ("client id", |r| r.client_id[15] ^= 1),
        ("key", |r| r.public_key[31] ^= 1),
        ("signature", |r| r.roster_signature[63] ^= 1),
    ];
    let mut rng = StdRng::seed_from_u64(19);
    for (what, edit) in edits {
        let (t, _) = matched(&mut rng);
        let refused = send_grant(t, EMAIL, edit).err();
        assert_eq!(refused, Some(PairError::InvalidInput), "{what}");
    }
    // Nothing signed at all.
    let (t, _) = matched(&mut rng);
    let roster = accepted(t.device());
    let refused = t.grant(&roster, &account(EMAIL, &seq(0x10))).err();
    assert_eq!(refused, Some(PairError::InvalidInput));

    // The reply was lost, and another device's list won the same counter without N in it. The
    // list has no entry to build from, and an entry taken from the channel is refused too.
    let (mut t, _) = matched(&mut rng);
    let _ = t.enrol_proof(
        &seq(0x50),
        &[0x33; 16],
        &[0x11; 16],
        &roster_digest(),
        &roster_signature(),
    );
    let other = List {
        signature: [0xee; 64],
        members: vec![([0x33; 16], [0x44; 32]), ([0x55; 16], [0x66; 32])],
    };
    assert!(other.accepted(&t.device().client_id).is_none());
    let mut wrong = other.accepted(&[0x55; 16]).unwrap();
    wrong.client_id = t.device().client_id;
    wrong.public_key = t.device().public_key;
    let refused = t.grant(&wrong, &account(EMAIL, &seq(0x10))).err();
    assert_eq!(refused, Some(PairError::InvalidInput));

    // A retry is signed again, and the grant follows the last one.
    let (mut t, n) = matched(&mut rng);
    let _ = t.enrol_proof(
        &seq(0x50),
        &[0x33; 16],
        &[0x11; 16],
        &roster_digest(),
        &[0xee; 64],
    );
    let (m5, _) = send_grant(t, "User@Example.COM", |_| ()).ok().unwrap();
    let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
        panic!("a grant was sent");
    };
    let got = n.grant();
    assert_eq!(got.tenant_id, [0x11; 16]);
    assert_eq!(got.roster_signature, roster_signature());
    assert_eq!(got.email, EMAIL);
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
            roster_signature().to_vec(),
        ];
        edit(&mut f);
        GrantMessage::decode(&lp(&f.iter().map(Vec::as_slice).collect::<Vec<_>>())).err()
    };
    assert_eq!(fields(&|_| ()), None);
    for i in 0..8 {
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
fn the_grant_checks_the_email() {
    let long = "a".repeat(255);
    let emails = [
        "",
        "a\nb@example.com",
        "User@example.com",
        "a\u{202e}b@example.com",
        "a\u{200f}@example.com",
        "a\u{2066}@example.com",
        &long,
    ];
    let mut g = grant();
    for email in emails {
        g.email = email.into();
        assert_eq!(g.encode().err(), Some(PairError::InvalidInput), "{email:?}");
        // The same email from a T that doesn't check.
        let sent = lp(&[
            &[5],
            &[1],
            &[0x11; 16],
            email.as_bytes(),
            &seq::<32>(0x10),
            &[0; 4],
            &seq::<16>(0x90),
            &roster_signature(),
        ]);
        let read = GrantMessage::decode(&sent).err();
        assert_eq!(read, Some(PairError::BadMessage), "{email:?}");
    }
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
        session_id: &[6; 16],
        handshake_hash: &[7; 32],
        tenant_id: &[1; 16],
        approver_client_id: &[2; 16],
        client_id: &[3; 16],
        public_key: &[4; 32],
        roster_digest: &[8; 32],
        roster_signature: &[5; 64],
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
        session_id: &[9; 16],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        roster_signature: &[9; 64],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        handshake_hash: &[9; 32],
        ..enrol
    }));
    assert!(!ok(&EnrolClaim {
        roster_digest: &[9; 32],
        ..enrol
    }));
    assert!(verify_enrol_proof(&public(&seq(0x51)), &enrol, &proof).is_err());

    let device = seq::<32>(0x20);
    let signin = SigninClaim {
        session_id: &[5; 16],
        handshake_hash: &[7; 32],
        tenant_id: &[1; 16],
        client_id: &[3; 16],
    };
    let proof = signin.sign(&SigningKey::from_bytes(&device));
    let ok = |claim: &SigninClaim<'_>| verify_signin_proof(&public(&device), claim, &proof).is_ok();
    assert!(ok(&signin));
    assert!(!ok(&SigninClaim {
        session_id: &[9; 16],
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        tenant_id: &[9; 16],
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        client_id: &[9; 16],
        ..signin
    }));
    assert!(!ok(&SigninClaim {
        handshake_hash: &[9; 32],
        ..signin
    }));
    assert!(verify_signin_proof(&public(&seq(0x21)), &signin, &proof).is_err());
}

/// One pairing up to the grant, with T's key and session id fixed. Returns the session id, the
/// handshake hash, T's enrolment proof and N's sign-in proof.
fn paired_with(
    rng: &mut StdRng,
    t_private: [u8; 32],
    session_id: [u8; 16],
) -> ([u8; 16], [u8; 32], [u8; 64], [u8; 64]) {
    let mut t = TrustedWaiting::with(
        relay(),
        session_id,
        x25519_public(&t_private),
        Zeroizing::new(t_private),
        Zeroizing::new(rnd(rng)),
        Zeroizing::new(rnd(rng)),
    );
    t.ephemeral = Some(rnd(rng));
    let (m1, n) = new_device(t.code(), rng);
    let (m2, t) = t.read_hello(&m1).ok().unwrap();
    let (m3, n) = n.read_commitment(&m2, &identity("A")).ok().unwrap();
    let (m4, t) = t.read_device(&m3).ok().unwrap().reveal().ok().unwrap();
    let n = n.read_reveal(&m4).ok().unwrap();
    let shown = n.digits().to_owned();
    let mut t = t
        .compare(&TypedDigits::parse(&shown).unwrap())
        .ok()
        .unwrap();
    let hash = *t.handshake_hash();
    let enrol = t.enrol_proof(
        &seq(0x50),
        &[0x33; 16],
        &[0x11; 16],
        &roster_digest(),
        &roster_signature(),
    );
    let (m5, _) = send_grant(t, EMAIL, |_| ()).ok().unwrap();
    let Ok(GrantReply::Granted(n)) = n.read_grant(&m5) else {
        panic!("a grant was sent");
    };
    assert_eq!(n.digits(), shown);
    (session_id, hash, enrol, n.signin_proof())
}

/// PC10: with the same devices, keys, account and list, proofs from one exchange can't stand in
/// for another's. First with two session ids, then with **the same session id**, so that only
/// the handshake differs.
#[test]
fn pc10_proofs_name_their_own_exchange() {
    use ed25519_dalek::SigningKey;
    let public = |seed: &[u8; 32]| SigningKey::from_bytes(seed).verifying_key().to_bytes();
    let device = identity("A");
    let (approver_key, device_key) = (public(&seq(0x50)), public(device.signing_seed));
    let enrols = |id: &[u8; 16], hash: &[u8; 32], proof: &[u8; 64]| {
        let claim = EnrolClaim {
            session_id: id,
            handshake_hash: hash,
            tenant_id: &[0x11; 16],
            approver_client_id: &[0x33; 16],
            client_id: &device.client_id,
            public_key: &device_key,
            roster_digest: &roster_digest(),
            roster_signature: &roster_signature(),
        };
        verify_enrol_proof(&approver_key, &claim, proof).is_ok()
    };
    let signs_in = |id: &[u8; 16], hash: &[u8; 32], proof: &[u8; 64]| {
        let claim = SigninClaim {
            session_id: id,
            handshake_hash: hash,
            tenant_id: &[0x11; 16],
            client_id: &device.client_id,
        };
        verify_signin_proof(&device_key, &claim, proof).is_ok()
    };
    let mut rng = StdRng::seed_from_u64(23);
    let t_private = rnd(&mut rng);
    let other_id = rnd(&mut rng);
    for second_id in [other_id, [0x42; 16]] {
        let first = paired_with(&mut rng, t_private, [0x42; 16]);
        let second = paired_with(&mut rng, t_private, second_id);
        assert_ne!(first.1, second.1, "a new handshake every time");
        for (id, hash, enrol, signin) in [first, second] {
            assert!(enrols(&id, &hash, &enrol) && signs_in(&id, &hash, &signin));
        }
        // The relay holds the second exchange's id and hash. The first one's proofs fail there.
        assert!(!enrols(&second.0, &second.1, &first.2));
        assert!(!signs_in(&second.0, &second.1, &first.3));
    }
}

// ------------------------------------------------------------ all-zero key agreement

/// Acts like X25519, except that the private key `[0xee; 32]` has the public key zero, with
/// which every exchange gives zero.
struct ZeroKeyDh(Box<dyn snow::types::Dh>);

impl ZeroKeyDh {
    fn is_zero(&self) -> bool {
        self.0.privkey().iter().all(|b| *b == 0xee)
    }
}

impl snow::types::Dh for ZeroKeyDh {
    fn name(&self) -> &'static str {
        self.0.name()
    }
    fn pub_len(&self) -> usize {
        32
    }
    fn priv_len(&self) -> usize {
        32
    }
    fn set(&mut self, privkey: &[u8]) {
        self.0.set(privkey);
    }
    fn generate(&mut self, rng: &mut dyn snow::types::Random) -> Result<(), snow::Error> {
        self.0.generate(rng)
    }
    fn pubkey(&self) -> &[u8] {
        if self.is_zero() {
            &[0; 32]
        } else {
            self.0.pubkey()
        }
    }
    fn privkey(&self) -> &[u8] {
        self.0.privkey()
    }
    fn dh(&self, pubkey: &[u8], out: &mut [u8]) -> Result<(), snow::Error> {
        self.0.dh(pubkey, out)?;
        if self.is_zero() {
            out[..32].fill(0);
        }
        Ok(())
    }
}

struct ZeroKeyResolver;

impl snow::resolvers::CryptoResolver for ZeroKeyResolver {
    fn resolve_rng(&self) -> Option<Box<dyn snow::types::Random>> {
        snow::resolvers::DefaultResolver.resolve_rng()
    }
    fn resolve_dh(&self, c: &snow::params::DHChoice) -> Option<Box<dyn snow::types::Dh>> {
        let dh = snow::resolvers::DefaultResolver.resolve_dh(c)?;
        Some(Box::new(ZeroKeyDh(dh)))
    }
    fn resolve_hash(&self, c: &snow::params::HashChoice) -> Option<Box<dyn snow::types::Hash>> {
        snow::resolvers::DefaultResolver.resolve_hash(c)
    }
    fn resolve_cipher(
        &self,
        c: &snow::params::CipherChoice,
    ) -> Option<Box<dyn snow::types::Cipher>> {
        snow::resolvers::DefaultResolver.resolve_cipher(c)
    }
}

/// Someone who has the code sends the public key zero, so that everyone can compute the key
/// agreement. `snow` alone accepts that, which shows the messages are otherwise right.
#[test]
fn an_all_zero_key_agreement_is_refused() {
    let mut rng = StdRng::seed_from_u64(24);
    let evil = || Builder::with_resolver(NOISE.parse().unwrap(), Box::new(ZeroKeyResolver));

    let private = rnd::<32>(&mut rng);
    let secret = rnd::<32>(&mut rng);
    let t = TrustedWaiting::with(
        relay(),
        rnd(&mut rng),
        x25519_public(&private),
        Zeroizing::new(private),
        Zeroizing::new(secret),
        Zeroizing::new(rnd(&mut rng)),
    );
    let code = PairingCode::parse(&t.code().to_text()).ok().unwrap();
    let mut m1 = [0u8; 48];
    evil()
        .remote_public_key(&code.trusted_public)
        .unwrap()
        .psk(0, &secret)
        .unwrap()
        .prologue(&code.prologue())
        .unwrap()
        .fixed_ephemeral_key_for_testing_only(&[0xee; 32])
        .build_initiator()
        .unwrap()
        .write_message(&[], &mut m1)
        .unwrap();
    assert_eq!(m1[..32], [0; 32]);
    let mut plain = raw_responder(&code, &private, &mut rng);
    assert!(plain.read_message(&m1, &mut []).is_ok());
    assert_eq!(t.read_hello(&m1).err(), Some(PairError::BadMessage));

    // The same from a sender of M2 that also has the private key of the code.
    let answer = |m1: &[u8]| {
        let mut state = evil()
            .local_private_key(&private)
            .unwrap()
            .psk(0, &secret)
            .unwrap()
            .prologue(&code.prologue())
            .unwrap()
            .fixed_ephemeral_key_for_testing_only(&[0xee; 32])
            .build_responder()
            .unwrap();
        state.read_message(m1, &mut []).unwrap();
        let mut m2 = [0u8; 80];
        state.write_message(&[7; 32], &mut m2).unwrap();
        m2
    };
    let mut plain = Builder::new(NOISE.parse().unwrap())
        .remote_public_key(&code.trusted_public)
        .unwrap()
        .psk(0, &secret)
        .unwrap()
        .prologue(&code.prologue())
        .unwrap()
        .build_initiator()
        .unwrap();
    plain.write_message(&[], &mut m1).unwrap();
    assert!(plain.read_message(&answer(&m1), &mut [0; 32]).is_ok());
    let (m1, n) = new_device(&code, &mut rng);
    let refused = n.read_commitment(&answer(&m1), &identity("A")).err();
    assert_eq!(refused, Some(PairError::BadMessage));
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

/// What T converts an address to is always what N accepts, with the same host.
#[test]
fn fuzz_addresses() {
    const PIECES: [&str; 22] = [
        "relay", "RELAY", "\u{e9}", "\u{3002}", "\u{ff0f}", ".", "..", "/", "//", ":", "80", "443",
        "%2e", "%61", "%", "@", "?", "#", "[::1]", "127.1", "0x7f", " ",
    ];
    let mut rng = StdRng::seed_from_u64(20);
    let mut converted = 0;
    for _ in 0..scaled(20_000) {
        let mut saved = String::from(["https://", "HTTP://"][rng.gen_range(0..2)]);
        for _ in 0..rng.gen_range(1..7) {
            saved.push_str(PIECES[rng.gen_range(0..PIECES.len())]);
        }
        if let Ok(address) = RelayAddress::from_saved(&saved) {
            let read = RelayAddress::from_code(address.as_str());
            assert!(read.is_some_and(|r| r == address), "{saved:?}");
            converted += 1;
        }
    }
    assert!(converted > 100, "{converted}");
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
