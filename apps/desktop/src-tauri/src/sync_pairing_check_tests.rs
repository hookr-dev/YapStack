//! The identity check on T (CRYPTO_SPEC PD1, PC14): a fingerprint only with the saved
//! enrolled set, otherwise the account password, and nothing added when the check fails.

use super::super::pairing_check::platform::{FakeReader, READER};
use super::super::pairing_check::*;
use super::*;

const PASSWORD: &str = "correct horse battery staple";
const SET: &[u8] = b"enrolled set one";

/// The relay's `auth_key` for `password`, and the wrap of T's vault key under it.
fn account_password(password: &str) -> (String, Vec<u8>) {
    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &SALT).unwrap();
    let (auth_key, master) = yapstack_crypto::kdf::split_keys(&stretch);
    let master: [u8; 32] = master.try_into().unwrap();
    let wrap = wrap_vault_key(&master, &KEY, WRAP_VAULT_PW_DOMAIN).unwrap();
    (B64.encode(auth_key), wrap)
}

fn reader(r: Option<FakeReader>) {
    *READER.lock().unwrap() = r;
}

fn with_set(set: &[u8], matches: bool) -> Option<FakeReader> {
    Some(FakeReader {
        set: Some(set.to_vec()),
        matches,
        ..Default::default()
    })
}

fn asked() -> usize {
    READER.lock().unwrap().as_ref().map_or(0, |r| r.asked)
}

fn forget_saved_set() {
    store_delete("biometric-set-v1", DELETE_REASON_SIGN_OUT).unwrap();
}

/// T at the identity check for N, with the relay knowing the account password.
async fn at_the_check() -> (
    String,
    Arc<Mutex<Relay>>,
    tokio::task::JoinHandle<Result<Flow, PairStop>>,
) {
    let relay = Relay {
        password: Some(account_password(PASSWORD)),
        ..relay_with_list()
    };
    let (url, relay) = serve(relay);
    trusted_at(&url);
    let (number, _, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    (url, relay, n)
}

fn uploads(relay: &Arc<Mutex<Relay>>) -> usize {
    relay.lock().unwrap().uploads.len()
}

async fn done(n: tokio::task::JoinHandle<Result<Flow, PairStop>>) {
    cancel_trusted().await;
    n.abort();
    reader(None);
    forget_saved_set();
    forget_pairings().await;
    let _ = clear_session();
}

// ----- The account password -----

#[tokio::test]
async fn without_a_fingerprint_the_account_password_adds_the_device() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(None);
    forget_saved_set();
    let (_, relay, n) = at_the_check().await;
    assert!(!identity_check().await.unwrap().biometrics);
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(uploads(&relay), 0);
    let added = add_with_password(PASSWORD.into()).await.unwrap();
    assert!(
        matches!(added, TrustedPairingDto::Added { .. }),
        "{added:?}"
    );
    assert_eq!(uploads(&relay), 1);
    done(n).await;
}

#[tokio::test]
async fn a_wrong_password_adds_nothing_and_can_be_typed_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(None);
    let (_, relay, n) = at_the_check().await;
    assert_eq!(
        add_with_password("not it".into()).await.unwrap_err(),
        WRONG_PASSWORD
    );
    assert_eq!(uploads(&relay), 0);
    // A wrong password is not a refused token: nothing is renewed.
    assert!(relay.lock().unwrap().renewals.is_empty());
    assert!(add_with_password(PASSWORD.into()).await.is_ok());
    done(n).await;
}

/// T's access token ran out: the relay refuses it with 401, T renews it once and sends the
/// password again.
#[tokio::test]
async fn a_refused_token_is_renewed_and_the_password_sent_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(None);
    let (_, relay, n) = at_the_check().await;
    {
        let mut r = relay.lock().unwrap();
        r.t_bearer = Some("t-access-2".into());
        r.password_tries = 0;
    }
    assert!(add_with_password(PASSWORD.into()).await.is_ok());
    {
        let r = relay.lock().unwrap();
        assert_eq!(r.renewals.len(), 1);
        assert_eq!(r.password_tries, 2);
    }
    assert_eq!(uploads(&relay), 1);
    done(n).await;
}

/// A relay that returns the wrap for any password: the wrap doesn't open to T's key with the
/// wrong one, so nothing is added.
#[tokio::test]
async fn a_relay_that_accepts_any_password_still_needs_the_right_one() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(None);
    let (_, relay, n) = at_the_check().await;
    relay.lock().unwrap().any_password = true;
    assert_eq!(
        add_with_password("not it".into()).await.unwrap_err(),
        WRONG_PASSWORD
    );
    assert_eq!(uploads(&relay), 0);
    // A wrap of another key opens with that password, and still isn't T's.
    relay.lock().unwrap().password = Some({
        let stretch = yapstack_crypto::kdf::client_stretch(b"not it", &SALT).unwrap();
        let (auth_key, master) = yapstack_crypto::kdf::split_keys(&stretch);
        let master: [u8; 32] = master.try_into().unwrap();
        let wrap = wrap_vault_key(&master, &[4; 32], WRAP_VAULT_PW_DOMAIN).unwrap();
        (B64.encode(auth_key), wrap)
    });
    assert_eq!(
        add_with_password("not it".into()).await.unwrap_err(),
        WRONG_PASSWORD
    );
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

/// A wrong password, and a dishonest relay's wrap, leave the saved enrolled set as it was:
/// only a password that opens T's key saves the set enrolled now.
#[tokio::test]
async fn a_failed_password_keeps_the_saved_set() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, true));
    save_enrolled_set();
    let before = store_get("biometric-set-v1").unwrap();
    assert!(before.is_some());
    reader(with_set(b"a finger added since", true));
    let (_, relay, n) = at_the_check().await;
    assert_eq!(
        add_with_password("not it".into()).await.unwrap_err(),
        WRONG_PASSWORD
    );
    assert_eq!(
        store_get("biometric-set-v1").unwrap(),
        before,
        "a wrong password"
    );
    relay.lock().unwrap().any_password = true;
    assert_eq!(
        add_with_password("not it".into()).await.unwrap_err(),
        WRONG_PASSWORD
    );
    assert_eq!(
        store_get("biometric-set-v1").unwrap(),
        before,
        "a dishonest relay"
    );
    done(n).await;
}

/// What the relay answers to the password, and what T makes of it.
#[tokio::test]
async fn only_wrong_password_is_a_wrong_password() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(None);
    let (_, relay, n) = at_the_check().await;
    // A token refused again after renewal is an expired sign-in.
    relay.lock().unwrap().password_reply = Some((401, "unauthorized"));
    let said = add_with_password(PASSWORD.into()).await.unwrap_err();
    assert_eq!(said, super::super::SIGN_IN_EXPIRED);
    assert_eq!(relay.lock().unwrap().renewals.len(), 1, "renewed once");
    // Another 403 is the relay's refusal, in plain words; its code goes to the log only.
    relay.lock().unwrap().password_reply = Some((403, "pair_not_open"));
    let said = add_with_password(PASSWORD.into()).await.unwrap_err();
    assert_ne!(said, WRONG_PASSWORD);
    assert!(said.contains("refused the password check"), "{said}");
    assert!(!said.contains("pair_not_open"), "{said}");
    // Too many tries.
    relay.lock().unwrap().password_reply = Some((429, "rate_limited"));
    let said = add_with_password(PASSWORD.into()).await.unwrap_err();
    assert!(said.starts_with("Too many tries"), "{said}");
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

// ----- A fingerprint -----

#[tokio::test]
async fn a_fingerprint_counts_only_with_the_saved_set() {
    let _slot = tests::SESSION_SLOT.lock().await;
    forget_saved_set();
    reader(with_set(SET, true));
    let (_, relay, n) = at_the_check().await;
    // Nothing saved yet (an update from an older app): the account password.
    assert!(!identity_check().await.unwrap().biometrics);
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(asked(), 0, "no prompt");
    assert_eq!(uploads(&relay), 0);
    // The password passes and saves the set.
    add_with_password(PASSWORD.into()).await.unwrap();
    done(n).await;

    reader(with_set(SET, true));
    save_enrolled_set();
    let (_, relay, n) = at_the_check().await;
    assert!(identity_check().await.unwrap().biometrics);
    let added = add_with_biometrics().await.unwrap();
    assert!(
        matches!(added, TrustedPairingDto::Added { .. }),
        "{added:?}"
    );
    assert_eq!(asked(), 1);
    assert_eq!(uploads(&relay), 1);
    done(n).await;
}

#[tokio::test]
async fn the_password_saves_the_enrolled_set() {
    let _slot = tests::SESSION_SLOT.lock().await;
    forget_saved_set();
    reader(with_set(SET, true));
    let (_, _relay, n) = at_the_check().await;
    add_with_password(PASSWORD.into()).await.unwrap();
    let saved = store_get("biometric-set-v1").unwrap();
    assert!(saved.is_some(), "saved");
    done(n).await;
}

#[tokio::test]
async fn a_cancelled_or_failed_fingerprint_adds_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, false));
    save_enrolled_set();
    let (_, relay, n) = at_the_check().await;
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(asked(), 1);
    assert_eq!(uploads(&relay), 0);
    // The account password still works after that.
    assert!(add_with_password(PASSWORD.into()).await.is_ok());
    done(n).await;
}

#[tokio::test]
async fn a_changed_enrolled_set_needs_the_password() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, true));
    save_enrolled_set();
    reader(with_set(b"someone added a finger", true));
    let (_, relay, n) = at_the_check().await;
    assert!(!identity_check().await.unwrap().biometrics);
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(asked(), 0, "no prompt");
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

#[tokio::test]
async fn a_finger_enrolled_during_the_prompt_adds_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, true));
    save_enrolled_set();
    reader(Some(FakeReader {
        set_after_prompt: Some(b"another".to_vec()),
        ..with_set(SET, true).unwrap()
    }));
    let (_, relay, n) = at_the_check().await;
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(asked(), 1);
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

#[tokio::test]
async fn no_reader_means_the_password() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, true));
    save_enrolled_set();
    reader(None);
    let (_, relay, n) = at_the_check().await;
    assert!(!identity_check().await.unwrap().biometrics);
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

/// Saving with no reader forgets the saved set, so a reader that comes back with the old set
/// doesn't count until the password is used again.
#[tokio::test]
async fn saving_without_a_reader_forgets_the_saved_set() {
    let _slot = tests::SESSION_SLOT.lock().await;
    reader(with_set(SET, true));
    save_enrolled_set();
    reader(None);
    save_enrolled_set();
    assert!(store_get("biometric-set-v1").unwrap().is_none());
    reader(with_set(SET, true));
    let (_, relay, n) = at_the_check().await;
    assert!(!identity_check().await.unwrap().biometrics);
    assert!(add_with_biometrics().await.is_err());
    assert_eq!(uploads(&relay), 0);
    done(n).await;
}

/// A password or recovery sign-in saves the set enrolled then.
#[tokio::test]
async fn signing_in_saves_the_enrolled_set() {
    let _slot = tests::SESSION_SLOT.lock().await;
    forget_saved_set();
    let (url, _relay) = serve(relay_with_list());
    trusted_at(&url);
    let t = load_session().unwrap().unwrap();
    reader(with_set(SET, true));
    saved_list::store_signed_in(&t, &first_list(), false).unwrap();
    assert!(store_get("biometric-set-v1").unwrap().is_some());
    reader(None);
    forget_saved_set();
    let _ = clear_session();
}
