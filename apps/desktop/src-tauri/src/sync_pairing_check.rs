//! The identity check on the trusted device (CRYPTO_SPEC PD1, §15.2, §15.8): a fingerprint or
//! face, or the account password. The computer's login password or PIN never counts.
//!
//! A fingerprint or face counts only while the set enrolled on the computer is the one saved
//! here. The set is saved when the user signs in with the password or the recovery code, when
//! a paired device is confirmed, and when the account password passed this check. Otherwise,
//! and on Windows, T asks for the account password.
//!
//! The check fails closed: no fingerprint reader, a changed set, a cancel or an error each
//! lead to the account password or to a stop, never to a pass. Only this module makes an
//! [`IdentityChecked`].

use super::pairing::{
    add_device, awaiting_identity, trusted_mailbox, PasswordAnswer, TrustedPairingDto,
};
use super::*;
use subtle::ConstantTimeEq;
use yapstack_crypto::rotation::{open_vault_key, VaultWrap};
use zeroize::Zeroizing;

/// The saved enrolled set: a SHA-256 digest of the system's domain state, in hex.
const SAVED_SET_ENTRY: &str = "biometric-set-v1";

pub(super) const WRONG_PASSWORD: &str = "That isn't your account password. Try again.";
const NOT_CHECKED: &str = "The check didn't pass. Try again, or use your account password.";
const USE_PASSWORD: &str = "Use your account password to add this device.";
const NOTHING_TO_ADD: &str = "Pairing stopped. Make a new code on your other computer.";

/// Proof that the identity check passed for this session and this device's key (PD1).
pub(super) struct IdentityChecked {
    session_id: [u8; 16],
    device_key: [u8; 32],
}

impl IdentityChecked {
    /// Only the checks below call this, and only once they passed.
    fn passed(session_id: [u8; 16], device_key: [u8; 32]) -> Self {
        Self {
            session_id,
            device_key,
        }
    }

    /// For tests of what comes after the check.
    #[cfg(test)]
    pub(super) fn for_test(session_id: [u8; 16], device_key: [u8; 32]) -> Self {
        Self::passed(session_id, device_key)
    }

    pub(super) fn session_id(&self) -> &[u8; 16] {
        &self.session_id
    }

    pub(super) fn device_key(&self) -> &[u8; 32] {
        &self.device_key
    }
}

/// How the check will be made, for the screen.
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IdentityCheckDto {
    /// The device to add, as T shows it.
    pub name: String,
    /// A fingerprint or face can be used. Otherwise the account password.
    pub biometrics: bool,
}

// ----- The enrolled set -----

fn digest_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The enrolled set now, as a digest. `None` when no fingerprint or face can be used.
fn enrolled_set() -> Option<String> {
    platform::enrolled_set().map(|state| digest_hex(&state))
}

/// Save the set enrolled now, or forget the saved one if there is none.
pub(super) fn save_enrolled_set() {
    match enrolled_set() {
        Some(set) => {
            let _ = store_set(SAVED_SET_ENTRY, &set);
        }
        // Deleted only when there is one: every sign-in comes here, and a credential delete
        // is logged, which would bury the entries the Windows logs are read for.
        None if matches!(store_get(SAVED_SET_ENTRY), Ok(None)) => {}
        None => {
            let _ = store_delete(SAVED_SET_ENTRY, DELETE_REASON_OVERWRITE);
        }
    }
}

/// A fingerprint or face counts: one can be used, and the enrolled set is the saved one.
pub(super) fn biometrics_count() -> bool {
    let (Some(now), Ok(Some(saved))) = (enrolled_set(), store_get(SAVED_SET_ENTRY)) else {
        return false;
    };
    now.as_bytes().ct_eq(saved.as_bytes()).into()
}

// ----- The owner check -----

/// Proof that the owner passed the check just now (PD1). Only the two checks below make one.
pub(super) struct OwnerChecked(());

pub(super) enum BiometricCheck {
    Passed(OwnerChecked),
    /// Cancelled, or no match.
    NotPassed,
    /// No fingerprint or face counts here. Ask for the account password.
    NotAvailable,
}

/// Ask for a fingerprint or face. `reason` follows the app's name in the prompt.
pub(super) async fn check_biometrics(reason: &str) -> BiometricCheck {
    if !biometrics_count() {
        return BiometricCheck::NotAvailable;
    }
    if !platform::ask(reason).await {
        return BiometricCheck::NotPassed;
    }
    // Someone could have enrolled a finger while the prompt was open.
    if !biometrics_count() {
        return BiometricCheck::NotAvailable;
    }
    BiometricCheck::Passed(OwnerChecked(()))
}

/// What a typed account password derives to. No `Debug`: both are secret.
pub(super) struct PasswordKeys {
    auth_key_b64: Zeroizing<String>,
    master_key: Zeroizing<[u8; 32]>,
}

impl PasswordKeys {
    /// What the relay checks.
    pub(super) fn auth_key_b64(&self) -> &str {
        &self.auth_key_b64
    }
}

pub(super) async fn password_keys(
    session: &Session,
    password: Zeroizing<String>,
) -> Result<PasswordKeys, String> {
    let salt = session
        .salt_enc_b64
        .as_deref()
        .and_then(|b| B64.decode(b).ok())
        .ok_or_else(|| "Sign in again first.".to_string())?;
    let stretched = tauri::async_runtime::spawn_blocking(move || {
        yapstack_crypto::kdf::client_stretch(password.as_bytes(), &salt).map(Zeroizing::new)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let (auth_key, master_key) = yapstack_crypto::kdf::split_keys(&stretched);
    let (auth_key, master_key) = (Zeroizing::new(auth_key), Zeroizing::new(master_key));
    Ok(PasswordKeys {
        auth_key_b64: Zeroizing::new(B64.encode(&*auth_key)),
        master_key: Zeroizing::new(
            master_key
                .as_slice()
                .try_into()
                .map_err(|_| "master_key length".to_string())?,
        ),
    })
}

pub(super) enum PasswordRefused {
    /// The wrap doesn't open.
    Wrong,
    /// It opens, to another vault key than the one held here.
    OtherKey,
}

/// The relay accepted the password and returned `wrap`. The password counts only if the wrap
/// opens to the vault key this device already holds, so a relay that waves any password through
/// gains nothing.
pub(super) fn check_password_wrap(
    session: &Session,
    keys: &PasswordKeys,
    wrap: &[u8],
) -> Result<OwnerChecked, PasswordRefused> {
    let opened = open_vault_key(
        VaultWrap::Password,
        &keys.master_key,
        wrap,
        session.tenant_id.as_bytes(),
        session.epoch,
    )
    .map_err(|_| PasswordRefused::Wrong)?;
    let held = session
        .vault_key()
        .map(Zeroizing::new)
        .map_err(|_| PasswordRefused::OtherKey)?;
    if !bool::from(opened.ct_eq(&*held)) {
        return Err(PasswordRefused::OtherKey);
    }
    save_enrolled_set();
    Ok(OwnerChecked(()))
}

// ----- Adding a device -----

/// What the check for the device waiting to be added will be.
pub(super) async fn identity_check() -> Option<IdentityCheckDto> {
    let (_, _, name) = awaiting_identity().await?;
    Some(IdentityCheckDto {
        name,
        biometrics: biometrics_count(),
    })
}

/// A fingerprint or face, then step 10. A cancel, an error, or a set that changed meanwhile
/// adds nothing.
pub(super) async fn add_with_biometrics() -> Result<TrustedPairingDto, String> {
    let (session_id, device_key, name) = awaiting_identity()
        .await
        .ok_or_else(|| NOTHING_TO_ADD.to_string())?;
    match check_biometrics(&format!(
        "add the device \u{2068}{name}\u{2069} to your account"
    ))
    .await
    {
        BiometricCheck::Passed(_) => {}
        BiometricCheck::NotPassed => return Err(NOT_CHECKED.to_string()),
        BiometricCheck::NotAvailable => return Err(USE_PASSWORD.to_string()),
    }
    add_device(IdentityChecked::passed(session_id, device_key)).await
}

/// The account password, then step 10 (§15.8). The relay checks the password, and T accepts it
/// only if the wrap it returns opens to the vault key T already holds, so a relay that waves
/// any password through gains nothing.
pub(super) async fn add_with_password(password: String) -> Result<TrustedPairingDto, String> {
    let password = Zeroizing::new(password);
    let (session_id, device_key, _) = awaiting_identity()
        .await
        .ok_or_else(|| NOTHING_TO_ADD.to_string())?;
    let mailbox = trusted_mailbox(&session_id)
        .await
        .ok_or_else(|| NOTHING_TO_ADD.to_string())?;
    let session = load_session()?.ok_or_else(|| "Sign in again first.".to_string())?;
    let keys = password_keys(&session, password).await?;
    let wrap = match mailbox.password_wrap(keys.auth_key_b64()).await {
        PasswordAnswer::Wrap(wrap) => wrap,
        PasswordAnswer::Wrong => return Err(WRONG_PASSWORD.to_string()),
        PasswordAnswer::Stop(why) => return Err(why),
    };
    if check_password_wrap(&session, &keys, &wrap).is_err() {
        return Err(WRONG_PASSWORD.to_string());
    }
    add_device(IdentityChecked::passed(session_id, device_key)).await
}

// ----- The platform -----

#[cfg(all(target_os = "macos", not(test)))]
mod platform {
    use objc2::rc::Retained;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};

    /// Biometrics only: this policy never falls back to the login password.
    const POLICY: LAPolicy = LAPolicy::DeviceOwnerAuthenticationWithBiometrics;

    fn context() -> Retained<LAContext> {
        // SAFETY: `new` makes an object owned by us; the methods below take no raw pointers.
        unsafe { LAContext::new() }
    }

    /// The domain state of the enrolled set, if a fingerprint can be used now.
    pub(super) fn enrolled_set() -> Option<Vec<u8>> {
        let ctx = context();
        // SAFETY: plain calls on an owned context.
        unsafe {
            ctx.canEvaluatePolicy_error(POLICY).ok()?;
            #[allow(deprecated)]
            ctx.evaluatedPolicyDomainState().map(|d| d.to_vec())
        }
    }

    /// Asks for a fingerprint. True only when one matched; a cancel or any error is false.
    pub(super) async fn ask(reason: &str) -> bool {
        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        // The Objective-C objects aren't `Send`, so none of them lives across the await.
        {
            let tx = std::sync::Mutex::new(Some(tx));
            let ctx = context();
            // A context that is released is invalidated, which would cancel the prompt. The
            // reply holds it until the answer arrives. This is not a lasting cycle: our own
            // `ctx` and `reply` go at the end of this block, the context keeps the reply only
            // until it has called it (once, for a match, a cancel, an error or an
            // invalidation), and releasing the reply then releases the context. Releasing the
            // context from inside the reply instead would free it while the framework may
            // still be using it.
            let keep = ctx.clone();
            let reason = NSString::from_str(reason);
            let reply = block2::RcBlock::new(move |ok: Bool, _error: *mut NSError| {
                let _ = &keep;
                if let Some(tx) = tx.lock().ok().and_then(|mut t| t.take()) {
                    let _ = tx.send(ok.as_bool());
                }
            });
            // SAFETY: plain calls on an owned context; the reply block only holds a
            // mutex-guarded sender and a retained context.
            unsafe {
                // No "Enter Password" button: the login password must not count.
                ctx.setLocalizedFallbackTitle(Some(&NSString::from_str("")));
                ctx.evaluatePolicy_localizedReason_reply(POLICY, &reason, &reply);
            }
        }
        // A reply dropped without an answer is a no.
        rx.await.unwrap_or(false)
    }
}

// The commands that ask run on Tauri's thread pool, so the prompt's future must be `Send`.
#[cfg(all(target_os = "macos", not(test)))]
const _: fn() = || {
    fn send<T: Send>(_: T) {}
    send(platform::ask(""));
};

/// Windows and every other system: no fingerprint or face counts, so the account password is
/// asked for (PD1).
#[cfg(all(not(target_os = "macos"), not(test)))]
mod platform {
    pub(super) fn enrolled_set() -> Option<Vec<u8>> {
        None
    }

    pub(super) async fn ask(_reason: &str) -> bool {
        false
    }
}

/// Tests set what the fingerprint reader reports and answers.
#[cfg(test)]
pub(super) mod platform {
    use std::sync::Mutex;

    #[derive(Clone, Default)]
    pub(crate) struct FakeReader {
        pub set: Option<Vec<u8>>,
        pub matches: bool,
        /// The set after the prompt, if someone enrolled a finger meanwhile.
        pub set_after_prompt: Option<Vec<u8>>,
        pub asked: usize,
    }

    pub(crate) static READER: Mutex<Option<FakeReader>> = Mutex::new(None);

    pub(super) fn enrolled_set() -> Option<Vec<u8>> {
        READER.lock().unwrap().as_ref()?.set.clone()
    }

    pub(super) async fn ask(_reason: &str) -> bool {
        let mut reader = READER.lock().unwrap();
        let Some(r) = reader.as_mut() else {
            return false;
        };
        r.asked += 1;
        if let Some(after) = r.set_after_prompt.take() {
            r.set = Some(after);
        }
        r.matches
    }
}
