// SPDX-License-Identifier: AGPL-3.0-only
//! The two sides of a pairing session, one type per step (CRYPTO_SPEC §15.4 to §15.6).

use std::fmt::Write as _;

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, TransportState};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::code::PairingCode;
use super::proofs::{self, EnrolClaim, SigninClaim};
use super::wire::{
    clean_label, decode_done, decode_reveal, encode_done, encode_reveal, is_platform, lp_secret,
    shorten_label, DeviceMessage, Grant, GrantMessage, Refusal,
};
use super::PairError;
use crate::hkdf;

const NOISE_PATTERN: &str = "Noise_NKpsk0_25519_ChaChaPoly_SHA256";
const COMMIT_DOMAIN: &[u8] = b"yapstack.pair.commit.v1";
const DIGITS_INFO: &[u8] = b"yapstack.pair.digits.v1";
const DIGITS: usize = 4;

type Secret = Zeroizing<[u8; 32]>;

fn random<const N: usize>() -> Result<Zeroizing<[u8; N]>, PairError> {
    let mut out = Zeroizing::new([0u8; N]);
    OsRng
        .try_fill_bytes(out.as_mut_slice())
        .map_err(|_| PairError::Random)?;
    Ok(out)
}

fn noise<'a>() -> Builder<'a> {
    Builder::new(NOISE_PATTERN.parse().expect("the pattern is a constant"))
}

/// Drop whatever `snow` says went wrong: it is never retried, and never shown.
fn failed(_: snow::Error) -> PairError {
    PairError::BadMessage
}

fn write_handshake(state: &mut HandshakeState, payload: &[u8]) -> Result<Vec<u8>, PairError> {
    let mut out = vec![0u8; 32 + payload.len() + 16];
    let len = state.write_message(payload, &mut out).map_err(failed)?;
    out.truncate(len);
    Ok(out)
}

/// Read a handshake message whose payload is exactly `N` bytes.
fn read_handshake<const N: usize>(
    state: &mut HandshakeState,
    message: &[u8],
) -> Result<[u8; N], PairError> {
    if message.len() != 32 + N + 16 {
        return Err(PairError::BadMessage);
    }
    let mut out = [0u8; N];
    state.read_message(message, &mut out).map_err(failed)?;
    Ok(out)
}

/// The channel after the handshake.
struct Channel {
    transport: TransportState,
    handshake_hash: [u8; 32],
}

impl Channel {
    fn new(state: HandshakeState) -> Result<Self, PairError> {
        let handshake_hash = state
            .get_handshake_hash()
            .try_into()
            .expect("SHA-256 handshake hash");
        Ok(Self {
            transport: state.into_transport_mode().map_err(failed)?,
            handshake_hash,
        })
    }

    fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, PairError> {
        let mut out = vec![0u8; plaintext.len() + 16];
        let len = self
            .transport
            .write_message(plaintext, &mut out)
            .map_err(failed)?;
        out.truncate(len);
        Ok(out)
    }

    fn open(&mut self, message: &[u8]) -> Result<Zeroizing<Vec<u8>>, PairError> {
        let mut out = Zeroizing::new(vec![0u8; message.len()]);
        let len = self
            .transport
            .read_message(message, &mut out)
            .map_err(failed)?;
        out.truncate(len);
        Ok(out)
    }
}

fn commitment(trusted_nonce: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(&*lp_secret(&[COMMIT_DOMAIN, trusted_nonce])).into()
}

/// Four decimal digits, leading zeros included.
fn digits(
    handshake_hash: &[u8; 32],
    trusted_nonce: &[u8; 32],
    new_nonce: &[u8; 32],
) -> Zeroizing<String> {
    let ikm = lp_secret(&[trusted_nonce, new_nonce]);
    let okm = Zeroizing::new(hkdf::extract_expand(handshake_hash, &ikm, DIGITS_INFO, 8));
    let n = u64::from_be_bytes(okm.as_slice().try_into().expect("asked for 8 bytes"));
    let mut text = Zeroizing::new(String::with_capacity(DIGITS));
    write!(text, "{:0DIGITS$}", n % 10_000).expect("a String can't fail");
    text
}

/// What the user typed on T. Checking its shape first means a slip of the finger that isn't
/// four digits doesn't use up the one try.
pub struct TypedDigits(Zeroizing<String>);

impl TypedDigits {
    /// `None` unless `text` is exactly four ASCII digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        (text.len() == DIGITS && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| Self(Zeroizing::new(text.to_owned())))
    }

    pub(super) fn matches(&self, expected: &str) -> bool {
        self.0.as_bytes().ct_eq(expected.as_bytes()).into()
    }
}

// ---------------------------------------------------------------- T, the trusted device

/// T shows its code and waits for M1.
pub struct TrustedWaiting {
    code: PairingCode,
    private: Secret,
    nonce: Secret,
    #[cfg(test)]
    pub(super) ephemeral: Option<[u8; 32]>,
}

impl TrustedWaiting {
    /// Make a new code for `relay_url`. Every secret in it is new.
    ///
    /// # Errors
    /// [`PairError::InvalidInput`] if the address isn't in the client's normal form.
    pub fn start(relay_url: &str) -> Result<Self, PairError> {
        let pair = noise().generate_keypair().map_err(|_| PairError::Random)?;
        let pair_private = Zeroizing::new(pair.private);
        let mut private = Zeroizing::new([0u8; 32]);
        private.copy_from_slice(&pair_private);
        let public = pair.public.try_into().expect("X25519 public key");
        Self::with(relay_url, *random()?, public, private, random()?, random()?)
    }

    pub(super) fn with(
        relay_url: &str,
        session_id: [u8; 16],
        public: [u8; 32],
        private: Secret,
        code_secret: Secret,
        nonce: Secret,
    ) -> Result<Self, PairError> {
        Ok(Self {
            code: PairingCode::new(relay_url, session_id, public, code_secret)?,
            private,
            nonce,
            #[cfg(test)]
            ephemeral: None,
        })
    }

    #[must_use]
    pub fn code(&self) -> &PairingCode {
        &self.code
    }

    /// Read M1. Success proves the sender had the code. Returns M2.
    ///
    /// # Errors
    /// [`PairError::BadMessage`].
    pub fn read_hello(self, m1: &[u8]) -> Result<(Vec<u8>, TrustedGreeted), PairError> {
        let prologue = self.code.prologue();
        let builder = noise()
            .local_private_key(self.private.as_slice())
            .and_then(|b| b.psk(0, &self.code.secret))
            .and_then(|b| b.prologue(&prologue))
            .map_err(failed)?;
        #[cfg(test)]
        let builder = match &self.ephemeral {
            Some(key) => builder.fixed_ephemeral_key_for_testing_only(key),
            None => builder,
        };
        let mut state = builder.build_responder().map_err(failed)?;
        read_handshake::<0>(&mut state, m1)?;
        let m2 = write_handshake(&mut state, &commitment(&self.nonce))?;
        let next = TrustedGreeted {
            channel: Channel::new(state)?,
            nonce: self.nonce,
        };
        Ok((m2, next))
    }
}

/// T has sent its commitment and waits for M3.
pub struct TrustedGreeted {
    channel: Channel,
    nonce: Secret,
}

impl TrustedGreeted {
    /// Read M3 and check N's signature over this session.
    ///
    /// # Errors
    /// [`PairError::BadMessage`].
    pub fn read_device(mut self, m3: &[u8]) -> Result<TrustedReceived, PairError> {
        let plain = self.channel.open(m3)?;
        let m = DeviceMessage::decode(&plain).ok_or(PairError::BadMessage)?;
        let signed = proofs::device_message(
            &self.channel.handshake_hash,
            &m.client_id,
            &m.public_key,
            &m.label,
            &m.platform,
        );
        proofs::verify(&m.public_key, &signed, &m.signature).map_err(|_| PairError::BadMessage)?;
        let expected = digits(&self.channel.handshake_hash, &self.nonce, &m.nonce);
        Ok(TrustedReceived {
            channel: self.channel,
            nonce: self.nonce,
            expected,
            device: PairedDevice {
                client_id: m.client_id,
                public_key: m.public_key,
                label: clean_label(&m.label),
                platform: m.platform,
            },
        })
    }
}

/// The device on the other end of the channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub client_id: [u8; 16],
    /// The key T puts in the roster. Never take one from the relay instead.
    pub public_key: [u8; 32],
    /// Chosen by the new device. Control and direction characters are already removed.
    pub label: String,
    pub platform: String,
}

/// T knows who claims to be joining, and has not answered yet.
pub struct TrustedReceived {
    channel: Channel,
    nonce: Secret,
    expected: Zeroizing<String>,
    device: PairedDevice,
}

impl TrustedReceived {
    /// The claimed id and key, for the roster check in step 6: drop the session if this id is
    /// listed with another key. The name is not available until the digits match.
    #[must_use]
    pub fn identity(&self) -> (&[u8; 16], &[u8; 32]) {
        (&self.device.client_id, &self.device.public_key)
    }

    /// Open the commitment. Returns M4.
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the channel fails, which a valid session can't cause.
    pub fn reveal(mut self) -> Result<(Vec<u8>, TrustedComparing), PairError> {
        let m4 = self.channel.seal(&encode_reveal(&self.nonce))?;
        let next = TrustedComparing {
            channel: self.channel,
            expected: self.expected,
            device: self.device,
        };
        Ok((m4, next))
    }
}

/// T waits for the user to type the digits shown on N.
pub struct TrustedComparing {
    channel: Channel,
    expected: Zeroizing<String>,
    device: PairedDevice,
}

impl TrustedComparing {
    /// The one try. A wrong number ends the session.
    ///
    /// # Errors
    /// [`PairError::WrongDigits`].
    pub fn compare(self, typed: &TypedDigits) -> Result<TrustedMatched, PairError> {
        if !typed.matches(&self.expected) {
            return Err(PairError::WrongDigits);
        }
        Ok(TrustedMatched {
            channel: self.channel,
            device: self.device,
        })
    }
}

/// The digits matched. T now signs and uploads the roster, then sends the grant.
pub struct TrustedMatched {
    channel: Channel,
    device: PairedDevice,
}

impl TrustedMatched {
    #[must_use]
    pub fn device(&self) -> &PairedDevice {
        &self.device
    }

    /// The proof that goes with the roster upload. It always names the device from the
    /// channel. Sign again with the new counter if the upload is retried.
    #[must_use]
    pub fn enrol_proof(
        &self,
        approver_seed: &[u8; 32],
        approver_client_id: &[u8; 16],
        tenant_id: &[u8; 16],
        roster_counter: u64,
    ) -> [u8; 64] {
        EnrolClaim {
            tenant_id,
            approver_client_id,
            client_id: &self.device.client_id,
            public_key: &self.device.public_key,
            roster_counter,
        }
        .sign(&SigningKey::from_bytes(approver_seed))
    }

    /// Hand over the account. Call this only after the relay accepted the roster (§15.4
    /// step 10): nothing here can check that. Returns M5.
    ///
    /// # Errors
    /// [`PairError::InvalidInput`] if the email or the fingerprint is malformed.
    pub fn grant(mut self, grant: &Grant) -> Result<(Vec<u8>, TrustedGranted), PairError> {
        let m5 = self.channel.seal(&grant.encode()?)?;
        let next = TrustedGranted {
            channel: self.channel,
        };
        Ok((m5, next))
    }

    /// Tell N why it can't be added, in place of the grant, and end the session.
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the channel fails, which a valid session can't cause.
    pub fn refuse(mut self, refusal: Refusal) -> Result<Vec<u8>, PairError> {
        self.channel.seal(&refusal.encode())
    }
}

/// T has sent the grant and waits for M6.
pub struct TrustedGranted {
    channel: Channel,
}

impl TrustedGranted {
    /// Read M6: N has signed in and saved the account.
    ///
    /// # Errors
    /// [`PairError::BadMessage`].
    pub fn read_done(mut self, m6: &[u8]) -> Result<(), PairError> {
        decode_done(&self.channel.open(m6)?).ok_or(PairError::BadMessage)
    }
}

// -------------------------------------------------------------------- N, the new device

/// N's own identity, saved before it is sent (§15.4 step 6).
pub struct DeviceIdentity<'a> {
    pub client_id: [u8; 16],
    /// Seed of the device's Ed25519 key.
    pub signing_seed: &'a [u8; 32],
    /// Cut to 64 bytes at a character boundary before it is signed and sent.
    pub label: &'a str,
    pub platform: &'a str,
}

/// N has sent M1 and waits for M2.
pub struct NewWaiting {
    state: HandshakeState,
}

impl NewWaiting {
    /// Use a code, after the user accepted its host name. Returns M1.
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the handshake can't start.
    pub fn start(code: &PairingCode) -> Result<(Vec<u8>, Self), PairError> {
        Self::start_with(code, |b| b)
    }

    pub(super) fn start_with(
        code: &PairingCode,
        adjust: impl for<'a> FnOnce(Builder<'a>) -> Builder<'a>,
    ) -> Result<(Vec<u8>, Self), PairError> {
        let prologue = code.prologue();
        let builder = noise()
            .remote_public_key(&code.trusted_public)
            .and_then(|b| b.psk(0, &code.secret))
            .and_then(|b| b.prologue(&prologue))
            .map_err(failed)?;
        let mut state = adjust(builder).build_initiator().map_err(failed)?;
        let m1 = write_handshake(&mut state, &[])?;
        Ok((m1, Self { state }))
    }

    /// Read M2. Success proves the sender holds the key in the code. Returns M3.
    ///
    /// # Errors
    /// [`PairError::BadMessage`], or [`PairError::InvalidInput`] for a bad `platform`.
    pub fn read_commitment(
        self,
        m2: &[u8],
        identity: &DeviceIdentity<'_>,
    ) -> Result<(Vec<u8>, NewCommitted), PairError> {
        self.read_commitment_with(m2, identity, random()?)
    }

    pub(super) fn read_commitment_with(
        mut self,
        m2: &[u8],
        identity: &DeviceIdentity<'_>,
        nonce: Secret,
    ) -> Result<(Vec<u8>, NewCommitted), PairError> {
        if !is_platform(identity.platform) {
            return Err(PairError::InvalidInput);
        }
        let trusted_commitment = read_handshake::<32>(&mut self.state, m2)?;
        let mut channel = Channel::new(self.state)?;
        let key = SigningKey::from_bytes(identity.signing_seed);
        let public_key = key.verifying_key().to_bytes();
        let label = shorten_label(identity.label);
        let signed = proofs::device_message(
            &channel.handshake_hash,
            &identity.client_id,
            &public_key,
            label,
            identity.platform,
        );
        let message = DeviceMessage {
            nonce,
            client_id: identity.client_id,
            public_key,
            label: label.to_owned(),
            platform: identity.platform.to_owned(),
            signature: ed25519_dalek::Signer::sign(&key, &signed).to_bytes(),
        };
        let m3 = channel.seal(&message.encode())?;
        let next = NewCommitted {
            channel,
            trusted_commitment,
            nonce: message.nonce,
            client_id: identity.client_id,
            key,
        };
        Ok((m3, next))
    }
}

/// N holds T's commitment, has sent its own value, and waits for M4.
pub struct NewCommitted {
    channel: Channel,
    trusted_commitment: [u8; 32],
    nonce: Secret,
    client_id: [u8; 16],
    key: SigningKey,
}

impl NewCommitted {
    /// Read M4 and check it against the commitment. Only then do the digits exist.
    ///
    /// # Errors
    /// [`PairError::Commitment`] if T changed its value, otherwise [`PairError::BadMessage`].
    pub fn read_reveal(mut self, m4: &[u8]) -> Result<NewShowing, PairError> {
        let plain = self.channel.open(m4)?;
        let trusted_nonce = decode_reveal(&plain).ok_or(PairError::BadMessage)?;
        if !bool::from(commitment(&trusted_nonce).ct_eq(&self.trusted_commitment)) {
            return Err(PairError::Commitment);
        }
        Ok(NewShowing {
            digits: digits(&self.channel.handshake_hash, &trusted_nonce, &self.nonce),
            channel: self.channel,
            client_id: self.client_id,
            key: self.key,
        })
    }
}

/// N shows the digits and waits for M5.
pub struct NewShowing {
    digits: Zeroizing<String>,
    channel: Channel,
    client_id: [u8; 16],
    key: SigningKey,
}

/// What T sent after the digits matched.
pub enum GrantReply {
    Granted(Box<NewGranted>),
    Refused(Refusal),
}

impl NewShowing {
    /// The four digits to show, and nowhere else: never log them or send them.
    #[must_use]
    pub fn digits(&self) -> &str {
        &self.digits
    }

    /// Read M5.
    ///
    /// # Errors
    /// [`PairError::UnsupportedVersion`] for a newer kind of grant, otherwise
    /// [`PairError::BadMessage`].
    pub fn read_grant(mut self, m5: &[u8]) -> Result<GrantReply, PairError> {
        Ok(match GrantMessage::decode(&self.channel.open(m5)?)? {
            GrantMessage::Refusal(refusal) => GrantReply::Refused(refusal),
            GrantMessage::Grant(grant) => GrantReply::Granted(Box::new(NewGranted {
                grant,
                channel: self.channel,
                client_id: self.client_id,
                key: self.key,
            })),
        })
    }
}

/// N holds the account, in memory only, until the relay's sign-in answer has been checked
/// against it (§15.7).
pub struct NewGranted {
    grant: Grant,
    channel: Channel,
    client_id: [u8; 16],
    key: SigningKey,
}

impl NewGranted {
    #[must_use]
    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    /// The proof for N's one sign-in with its device key, over a nonce from the relay.
    #[must_use]
    pub fn signin_proof(&self, nonce: &[u8; 32]) -> [u8; 64] {
        SigninClaim {
            nonce,
            client_id: &self.client_id,
            public_key: &self.key.verifying_key().to_bytes(),
            email: &self.grant.email,
        }
        .sign(&self.key)
    }

    /// Returns M6 and the grant. Call this once the session is saved (§15.4 step 13).
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the channel fails, which a valid session can't cause.
    pub fn finish(mut self) -> Result<(Vec<u8>, Grant), PairError> {
        let m6 = self.channel.seal(&encode_done())?;
        Ok((m6, self.grant))
    }
}
