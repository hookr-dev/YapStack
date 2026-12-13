// SPDX-License-Identifier: AGPL-3.0-only
//! Plaintext layout of the pairing messages (CRYPTO_SPEC §15.4, §15.7). Decoding is strict:
//! exactly one byte string decodes to a given value.

use zeroize::Zeroizing;

use super::PairError;
use crate::aead::lp;

pub(super) const MAX_LABEL_BYTES: usize = 64;
const UNNAMED_DEVICE: &str = "Unnamed device";
const MAX_PLATFORM_BYTES: usize = 32;
const MAX_EMAIL_BYTES: usize = 254;
const FINGERPRINT_CHARS: usize = 16;

const TAG_DEVICE: u8 = 0x03;
const TAG_REVEAL: u8 = 0x04;
const TAG_GRANT: u8 = 0x05;
const TAG_DONE: u8 = 0x06;
const TAG_REFUSAL: u8 = 0x07;
const GRANT_VERSION: u8 = 0x01;
const REASON_OTHER_ACCOUNT: u8 = 0x01;

/// [`lp`] allocates its exact size once, so wrapping the result leaves no stray copy.
pub(super) fn lp_secret(fields: &[&[u8]]) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(lp(fields))
}

pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }

    fn field(&mut self, max: usize) -> Option<&'a [u8]> {
        let (len, rest) = self.0.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_be_bytes(*len)).ok()?;
        if len > max || len > rest.len() {
            return None;
        }
        let (field, rest) = rest.split_at(len);
        self.0 = rest;
        Some(field)
    }

    pub(super) fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.field(N)?.try_into().ok()
    }

    pub(super) fn secret<const N: usize>(&mut self) -> Option<Zeroizing<[u8; N]>> {
        let field = self.field(N)?;
        let mut out = Zeroizing::new([0u8; N]);
        (field.len() == N).then(|| out.copy_from_slice(field))?;
        Some(out)
    }

    pub(super) fn text(&mut self, max: usize) -> Option<&'a str> {
        std::str::from_utf8(self.field(max)?).ok()
    }

    pub(super) fn at_end(&self) -> bool {
        self.0.is_empty()
    }

    fn tag(&mut self, tag: u8) -> Option<()> {
        (self.array()? == [tag]).then_some(())
    }
}

/// M3: who N is, signed for this session.
pub(super) struct DeviceMessage {
    pub(super) nonce: Zeroizing<[u8; 32]>,
    pub(super) client_id: [u8; 16],
    pub(super) public_key: [u8; 32],
    pub(super) label: String,
    pub(super) platform: String,
    pub(super) signature: [u8; 64],
}

impl DeviceMessage {
    pub(super) fn encode(&self) -> Zeroizing<Vec<u8>> {
        lp_secret(&[
            &[TAG_DEVICE],
            self.nonce.as_slice(),
            &self.client_id,
            &self.public_key,
            self.label.as_bytes(),
            self.platform.as_bytes(),
            &self.signature,
        ])
    }

    pub(super) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader::new(bytes);
        r.tag(TAG_DEVICE)?;
        let m = Self {
            nonce: r.secret()?,
            client_id: r.array()?,
            public_key: r.array()?,
            label: r.text(MAX_LABEL_BYTES)?.to_owned(),
            platform: r
                .text(MAX_PLATFORM_BYTES)
                .filter(|p| is_platform(p))?
                .to_owned(),
            signature: r.array()?,
        };
        r.at_end().then_some(m)
    }
}

pub(super) fn is_platform(platform: &str) -> bool {
    (1..=MAX_PLATFORM_BYTES).contains(&platform.len())
        && platform.bytes().all(|b| b.is_ascii_graphic())
}

/// Characters that can hide or reorder the text around them on screen.
fn is_control_or_direction(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// White space, Unicode's `Default_Ignorable_Code_Point` characters and the blank Braille
/// cell. They may be part of a name (emoji use some) but can't be all of it.
fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{2800}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}' | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

fn clean(label: &str) -> String {
    label
        .chars()
        .filter(|c| !is_control_or_direction(*c))
        .collect()
}

/// The name N sends: cleaned, then cut to the wire limit without splitting a character.
pub(super) fn wire_label(label: &str) -> String {
    let mut label = clean(label);
    label.truncate(label.floor_char_boundary(MAX_LABEL_BYTES));
    label
}

/// The name both devices show for a label from M3.
pub(super) fn shown_name(wire_label: &str) -> String {
    let name = clean(wire_label);
    if name.chars().all(is_invisible) {
        UNNAMED_DEVICE.to_owned()
    } else {
        name
    }
}

pub(super) fn encode_reveal(nonce: &[u8; 32]) -> Zeroizing<Vec<u8>> {
    lp_secret(&[&[TAG_REVEAL], nonce])
}

pub(super) fn decode_reveal(bytes: &[u8]) -> Option<Zeroizing<[u8; 32]>> {
    let mut r = Reader::new(bytes);
    r.tag(TAG_REVEAL)?;
    let nonce = r.secret()?;
    r.at_end().then_some(nonce)
}

pub(super) fn encode_done() -> Vec<u8> {
    lp(&[&[TAG_DONE]])
}

pub(super) fn decode_done(bytes: &[u8]) -> Option<()> {
    let mut r = Reader::new(bytes);
    r.tag(TAG_DONE)?;
    r.at_end().then_some(())
}

/// What N receives, and then holds the relay to (§15.7). Has no `Debug`, and erases the
/// vault key on drop.
pub struct Grant {
    pub tenant_id: [u8; 16],
    /// In lower case.
    pub email: String,
    pub vault_key: Zeroizing<[u8; 32]>,
    pub vault_key_epoch: u32,
    pub salt_enc: [u8; 16],
    /// Counter and fingerprint of the roster T signed and the relay accepted, with N in it.
    pub roster_counter: u64,
    pub roster_fingerprint: String,
}

/// Why T stopped after the digits matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The relay holds N's device id under another account. N can start again with a new one.
    OtherAccount,
}

pub(super) enum GrantMessage {
    Grant(Grant),
    Refusal(Refusal),
}

impl Grant {
    pub(super) fn encode(&self) -> Result<Zeroizing<Vec<u8>>, PairError> {
        if !is_email(&self.email) || !is_fingerprint(&self.roster_fingerprint) {
            return Err(PairError::InvalidInput);
        }
        Ok(lp_secret(&[
            &[TAG_GRANT],
            &[GRANT_VERSION],
            &self.tenant_id,
            self.email.as_bytes(),
            self.vault_key.as_slice(),
            &self.vault_key_epoch.to_be_bytes(),
            &self.salt_enc,
            &self.roster_counter.to_be_bytes(),
            self.roster_fingerprint.as_bytes(),
        ]))
    }
}

impl Refusal {
    pub(super) fn encode(self) -> Vec<u8> {
        let reason = match self {
            Self::OtherAccount => REASON_OTHER_ACCOUNT,
        };
        lp(&[&[TAG_REFUSAL], &[reason]])
    }
}

impl GrantMessage {
    pub(super) fn decode(bytes: &[u8]) -> Result<Self, PairError> {
        let mut r = Reader::new(bytes);
        match r.array::<1>().ok_or(PairError::BadMessage)? {
            [TAG_GRANT] => match r.array::<1>().ok_or(PairError::BadMessage)? {
                [GRANT_VERSION] => Self::decode_grant(r).ok_or(PairError::BadMessage),
                _ => Err(PairError::UnsupportedVersion),
            },
            [TAG_REFUSAL] => match (r.array::<1>(), r.at_end()) {
                (Some([REASON_OTHER_ACCOUNT]), true) => Ok(Self::Refusal(Refusal::OtherAccount)),
                _ => Err(PairError::BadMessage),
            },
            _ => Err(PairError::BadMessage),
        }
    }

    fn decode_grant(mut r: Reader<'_>) -> Option<Self> {
        let grant = Grant {
            tenant_id: r.array()?,
            email: r.text(MAX_EMAIL_BYTES).filter(|e| is_email(e))?.to_owned(),
            vault_key: r.secret()?,
            vault_key_epoch: u32::from_be_bytes(r.array()?),
            salt_enc: r.array()?,
            roster_counter: u64::from_be_bytes(r.array()?),
            roster_fingerprint: r
                .text(FINGERPRINT_CHARS)
                .filter(|f| is_fingerprint(f))?
                .to_owned(),
        };
        r.at_end().then_some(Self::Grant(grant))
    }
}

fn is_email(email: &str) -> bool {
    (1..=MAX_EMAIL_BYTES).contains(&email.len())
        && !email.chars().any(is_control_or_direction)
        && email.to_lowercase() == email
}

/// §7.5.5: 80 bits in unpadded base32.
fn is_fingerprint(fingerprint: &str) -> bool {
    fingerprint.len() == FINGERPRINT_CHARS
        && fingerprint
            .bytes()
            .all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'))
}
