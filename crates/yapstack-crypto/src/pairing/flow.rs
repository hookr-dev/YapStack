// SPDX-License-Identifier: AGPL-3.0-only
//! The two sides of a pairing session, one type per step (CRYPTO_SPEC §15.4 to §15.6).

use std::fmt::Write as _;

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, TransportState};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use super::address::RelayAddress;
use super::code::PairingCode;
use super::dh;
use super::proofs::{self, EnrolClaim, SigninClaim};
use super::wire::{
    decode_done, decode_reveal, encode_done, encode_reveal, is_platform, lp_secret, shown_name,
    wire_label, DeviceMessage, Grant, GrantMessage, Refusal, MAX_MESSAGE_BYTES,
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
    let pattern = NOISE_PATTERN.parse().expect("the pattern is a constant");
    Builder::with_resolver(pattern, Box::new(dh::Resolver))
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
    session_id: [u8; 16],
}

impl Channel {
    fn new(state: HandshakeState, session_id: [u8; 16]) -> Result<Self, PairError> {
        let handshake_hash = state
            .get_handshake_hash()
            .try_into()
            .expect("SHA-256 handshake hash");
        Ok(Self {
            transport: state.into_transport_mode().map_err(failed)?,
            handshake_hash,
            session_id,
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
        if message.len() > MAX_MESSAGE_BYTES {
            return Err(PairError::BadMessage);
        }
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
    /// Make a new code. Every secret in it is new.
    ///
    /// # Errors
    /// [`PairError::Random`].
    pub fn start(relay: RelayAddress) -> Result<Self, PairError> {
        let pair = noise().generate_keypair().map_err(|_| PairError::Random)?;
        let pair_private = Zeroizing::new(pair.private);
        let mut private = Zeroizing::new([0u8; 32]);
        private.copy_from_slice(&pair_private);
        let public = pair.public.try_into().expect("X25519 public key");
        Ok(Self::with(
            relay,
            *random()?,
            public,
            private,
            random()?,
            random()?,
        ))
    }

    pub(super) fn with(
        relay: RelayAddress,
        session_id: [u8; 16],
        public: [u8; 32],
        private: Secret,
        code_secret: Secret,
        nonce: Secret,
    ) -> Self {
        Self {
            code: PairingCode::new(relay, session_id, public, code_secret),
            private,
            nonce,
            #[cfg(test)]
            ephemeral: None,
        }
    }

    #[must_use]
    pub fn code(&self) -> &PairingCode {
        &self.code
    }

    /// Read M1. Whoever made it had the code. Returns M2.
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
            channel: Channel::new(state, *self.code.session_id())?,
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
                name: shown_name(&m.label),
                platform: m.platform,
            },
        })
    }
}

/// The device on the other end of the channel. Has no `Debug`: it holds a device name.
#[derive(Clone, PartialEq, Eq)]
pub struct PairedDevice {
    pub client_id: [u8; 16],
    /// The key T puts in the roster. Never take one from the relay instead.
    pub public_key: [u8; 32],
    /// Chosen by the new device, and exactly what that device shows as its own name. Use it
    /// as the label in the roster too.
    pub name: String,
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
            signed: None,
        })
    }
}

/// The digits matched. T now signs and uploads the roster, then sends the grant.
pub struct TrustedMatched {
    channel: Channel,
    device: PairedDevice,
    /// Tenant, and signature of the roster last signed.
    signed: Option<([u8; 16], [u8; 64])>,
}

/// The roster the relay accepted, with the new device in it.
///
/// Only the code that uploads the roster should build one, and only after the relay accepted
/// the upload, or after T read the list again and found exactly the signature it made (§15.4 step
/// 10). This prevents a mistake in the calling code. It can't stop a caller that lies.
pub struct AcceptedRoster {
    /// The paired device's entry, read from the accepted list itself. Never copy it from
    /// [`TrustedMatched::device`]: the check in [`TrustedMatched::grant`] would then compare
    /// the device with itself.
    pub client_id: [u8; 16],
    pub public_key: [u8; 32],
    pub roster_signature: [u8; 64],
}

/// The rest of what T hands over.
pub struct AccountToShare<'a> {
    /// Any case. It is sent in lower case.
    pub email: &'a str,
    pub vault_key: &'a [u8; 32],
    pub vault_key_epoch: u32,
    pub salt_enc: [u8; 16],
}

impl TrustedMatched {
    #[must_use]
    pub fn device(&self) -> &PairedDevice {
        &self.device
    }

    /// The proof that goes with the roster upload. It always names the session and the device
    /// from the channel. Sign again if the upload is retried with another roster.
    ///
    /// Call it only after the identity check, and check right before that the roster this one
    /// is built on lists T's own id with T's own key (§15.4 step 10).
    #[must_use]
    pub fn enrol_proof(
        &mut self,
        approver_seed: &[u8; 32],
        approver_client_id: &[u8; 16],
        tenant_id: &[u8; 16],
        roster_digest: &[u8; 32],
        roster_signature: &[u8; 64],
    ) -> [u8; 64] {
        self.signed = Some((*tenant_id, *roster_signature));
        EnrolClaim {
            session_id: &self.channel.session_id,
            handshake_hash: &self.channel.handshake_hash,
            tenant_id,
            approver_client_id,
            client_id: &self.device.client_id,
            public_key: &self.device.public_key,
            roster_digest,
            roster_signature,
        }
        .sign(&SigningKey::from_bytes(approver_seed))
    }

    /// Sent with the roster upload, beside the proof. The relay keeps it with the enrolment
    /// and checks the new device's sign-in against it.
    #[must_use]
    pub fn handshake_hash(&self) -> &[u8; 32] {
        &self.channel.handshake_hash
    }

    /// Hand over the account. Returns M5.
    ///
    /// # Errors
    /// [`PairError::InvalidInput`] if `accepted` is not the roster that the last
    /// [`Self::enrol_proof`] was made for, or lists another id or key than this channel's
    /// device, or if the email is malformed.
    pub fn grant(
        mut self,
        accepted: &AcceptedRoster,
        account: &AccountToShare<'_>,
    ) -> Result<(Vec<u8>, TrustedGranted), PairError> {
        let Some((tenant_id, roster_signature)) = self.signed else {
            return Err(PairError::InvalidInput);
        };
        if roster_signature != accepted.roster_signature
            || accepted.client_id != self.device.client_id
            || accepted.public_key != self.device.public_key
        {
            return Err(PairError::InvalidInput);
        }
        let grant = Grant {
            tenant_id,
            email: account.email.to_lowercase(),
            vault_key: Zeroizing::new(*account.vault_key),
            vault_key_epoch: account.vault_key_epoch,
            salt_enc: account.salt_enc,
            roster_signature,
        };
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
    /// Read M6: N has signed in and staged the account.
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
    /// The device's name. It is cleaned and cut to 64 bytes before it is signed and sent, so
    /// show [`NewShowing::device_name`] and not this.
    pub label: &'a str,
    pub platform: &'a str,
}

/// N has sent M1 and waits for M2.
pub struct NewWaiting {
    state: HandshakeState,
    session_id: [u8; 16],
}

impl NewWaiting {
    /// Use a code, after the user accepted [`RelayAddress::shown`]. A code starts one session. Returns M1.
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the handshake can't start.
    pub fn start(code: PairingCode) -> Result<(Vec<u8>, Self), PairError> {
        Self::start_with(&code, |b| b)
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
        let session_id = *code.session_id();
        Ok((m1, Self { state, session_id }))
    }

    /// Read M2. Whoever made it has the private key that belongs to the code, which does not say
    /// whose device or account that is. Returns M3.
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
        let mut channel = Channel::new(self.state, self.session_id)?;
        let key = SigningKey::from_bytes(identity.signing_seed);
        let public_key = key.verifying_key().to_bytes();
        let label = wire_label(identity.label);
        let signed = proofs::device_message(
            &channel.handshake_hash,
            &identity.client_id,
            &public_key,
            &label,
            identity.platform,
        );
        let message = DeviceMessage {
            nonce,
            client_id: identity.client_id,
            public_key,
            label,
            platform: identity.platform.to_owned(),
            signature: ed25519_dalek::Signer::sign(&key, &signed).to_bytes(),
        };
        let m3 = channel.seal(&message.encode())?;
        let next = NewCommitted {
            channel,
            trusted_commitment,
            name: shown_name(&message.label),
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
    name: String,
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
            name: self.name,
            client_id: self.client_id,
            key: self.key,
        })
    }
}

/// N shows the digits and waits for M5.
pub struct NewShowing {
    digits: Zeroizing<String>,
    channel: Channel,
    name: String,
    client_id: [u8; 16],
    key: SigningKey,
}

/// What T sent after the digits matched.
pub enum GrantReply {
    Granted(Box<NewGranted>),
    Refused(Refusal),
}

impl NewShowing {
    /// The four digits to show. Never log them or send them.
    #[must_use]
    pub fn digits(&self) -> &str {
        &self.digits
    }

    /// This device's name as T shows it.
    #[must_use]
    pub fn device_name(&self) -> &str {
        &self.name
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
                digits: self.digits,
                channel: self.channel,
                name: self.name,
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
    digits: Zeroizing<String>,
    channel: Channel,
    name: String,
    client_id: [u8; 16],
    key: SigningKey,
}

impl NewGranted {
    #[must_use]
    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    /// This device's name as T shows it, for the question in step 14. Save it with the
    /// session, because the question can be answered after a restart.
    #[must_use]
    pub fn device_name(&self) -> &str {
        &self.name
    }

    /// The digits both devices showed, for the same question. Save them with the session.
    #[must_use]
    pub fn digits(&self) -> &str {
        &self.digits
    }

    /// The proof for N's one sign-in with its device key.
    #[must_use]
    pub fn signin_proof(&self) -> [u8; 64] {
        SigninClaim {
            session_id: &self.channel.session_id,
            handshake_hash: &self.channel.handshake_hash,
            tenant_id: &self.grant.tenant_id,
            client_id: &self.client_id,
        }
        .sign(&self.key)
    }

    /// Returns M6 and the grant. Call this once the session is staged (§15.4 step 13).
    ///
    /// # Errors
    /// [`PairError::BadMessage`] if the channel fails, which a valid session can't cause.
    pub fn finish(mut self) -> Result<(Vec<u8>, Grant), PairError> {
        let m6 = self.channel.seal(&encode_done())?;
        Ok((m6, self.grant))
    }
}

#[cfg(test)]
mod limit {
    use super::*;

    /// Two ends of a finished handshake. Any pattern does: only the transport is used.
    fn channels() -> (Channel, Channel) {
        let pattern = "Noise_NN_25519_ChaChaPoly_SHA256";
        let mut a = Builder::new(pattern.parse().unwrap())
            .build_initiator()
            .unwrap();
        let mut b = Builder::new(pattern.parse().unwrap())
            .build_responder()
            .unwrap();
        let mut buf = [0u8; 128];
        let len = a.write_message(&[], &mut buf).unwrap();
        b.read_message(&buf[..len], &mut []).unwrap();
        let len = b.write_message(&[], &mut buf).unwrap();
        a.read_message(&buf[..len], &mut []).unwrap();
        (
            Channel::new(a, [0; 16]).unwrap(),
            Channel::new(b, [0; 16]).unwrap(),
        )
    }

    #[test]
    fn a_message_over_the_limit_is_refused_before_it_is_read() {
        let (mut a, mut b) = channels();
        let at_limit = a.seal(&vec![7; MAX_MESSAGE_BYTES - 16]).unwrap();
        assert_eq!(at_limit.len(), MAX_MESSAGE_BYTES);
        assert_eq!(b.open(&at_limit).unwrap().len(), MAX_MESSAGE_BYTES - 16);
        let over = a.seal(&vec![7; MAX_MESSAGE_BYTES - 15]).unwrap();
        assert_eq!(over.len(), MAX_MESSAGE_BYTES + 1);
        assert_eq!(b.open(&over).err(), Some(PairError::BadMessage));
    }
}
