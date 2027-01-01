//! A new recovery code (CRYPTO_SPEC §16.7) on the device: the owner check, the check of the key
//! it holds, and every way the relay can answer. The relay here keeps the code's version, wrap
//! and `recovery_auth_key` as the real one does, checks the device's proof, and can lose replies.

use super::super::pairing_check::platform::{FakeReader, READER};
use super::super::recovery_code::*;
use super::*;
use yapstack_crypto::recovery::ReplaceClaim;
use yapstack_crypto::rotation::{open_vault_key, seal_vault_key, Keyring, VaultWrap};

const PASSWORD: &str = "correct horse battery staple";
const SET: &[u8] = b"enrolled set one";

type Stop = RecoveryCodeStop;

// ----- The relay -----

/// What happens to one `PUT /auth/recovery-code`.
#[derive(Clone, Copy)]
pub(super) enum Put {
    Handled,
    /// Accepted, and the reply never arrives.
    ReplyLost,
    /// Lost before the relay handled it.
    NotHandled,
    Refused(u16, &'static str),
    /// Not handled, and answered as if a code of this version counts: this one, or another.
    Claims(u64, bool),
}

pub(super) struct Codes {
    /// The relay is too old: `/sync/info` doesn't list it, and the routes are 404.
    old: bool,
    version: u64,
    /// The epoch of the account's key, `KEY`.
    epoch: u32,
    by: Option<Uuid>,
    /// The current wrap and `recovery_auth_key`.
    wrap: Vec<u8>,
    auth: Vec<u8>,
    puts: Vec<Put>,
    /// The body of every PUT.
    sent: Vec<Vec<u8>>,
    /// The `auth_key` that counts, and what the password wrap holds.
    password: (String, Vec<u8>),
    any_password: bool,
    /// The only access token that is accepted, if set.
    bearer: Option<&'static str>,
    /// What every request without an answer above gets.
    refuse_reads: Option<(u16, &'static str)>,
    /// Everything the app sent.
    seen: Vec<u8>,
}

fn wrapped_password(password: &str, key: &[u8; 32]) -> (String, Vec<u8>) {
    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &SALT).unwrap();
    let (auth_key, master) = yapstack_crypto::kdf::split_keys(&stretch);
    let master: [u8; 32] = master.try_into().unwrap();
    (
        B64.encode(auth_key),
        wrap_vault_key(&master, key, WRAP_VAULT_PW_DOMAIN).unwrap(),
    )
}

fn wrap_hash(wrap: &[u8]) -> String {
    use sha2::Digest as _;
    B64.encode(sha2::Sha256::digest(wrap))
}

const OLD_CODE: [u8; 20] = [0x5a; 20];

impl Codes {
    fn new() -> Self {
        let (key, auth) = recovery_key_and_auth(&OLD_CODE);
        Self {
            old: false,
            version: 0,
            epoch: 0,
            by: None,
            wrap: wrap_vault_key(&key, &KEY, WRAP_VAULT_REC_DOMAIN).unwrap(),
            auth: auth.to_vec(),
            puts: Vec::new(),
            sent: Vec::new(),
            password: wrapped_password(PASSWORD, &KEY),
            any_password: false,
            bearer: None,
            refuse_reads: None,
            seen: Vec::new(),
        }
    }

    /// The vault key that `code` recovers, if the relay accepts it.
    fn recovers(&self, code: &str) -> Option<[u8; 32]> {
        let code: [u8; 20] = data_encoding::BASE32_NOPAD
            .decode(code.as_bytes())
            .unwrap()
            .try_into()
            .unwrap();
        let (key, auth) = recovery_key_and_auth(&code);
        (self.auth == auth).then(|| {
            let tenant = Uuid::from_u128(TENANT);
            let kind = VaultWrap::Recovery;
            *open_vault_key(kind, &key, &self.wrap, tenant.as_bytes(), self.epoch).unwrap()
        })
    }

    /// Another device replaces the code.
    fn replaced_by(&mut self, id: u128) {
        self.version += 1;
        self.by = Some(Uuid::from_u128(id));
        self.auth = vec![0; 32];
        self.wrap = Uuid::new_v4().as_bytes().to_vec();
    }

    fn put(&mut self, body: &[u8]) -> Option<Reply> {
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        let bytes = |f: &str| B64.decode(v[f].as_str().unwrap()).unwrap();
        let (version, wrap) = (
            v["version"].as_u64().unwrap(),
            bytes("wrapped_vault_key_recovery"),
        );
        let auth = bytes("recovery_auth_key");
        let device = Uuid::from_u128(1);
        ReplaceClaim {
            tenant_id: Uuid::from_u128(TENANT).as_bytes(),
            client_id: device.as_bytes(),
            version,
            vault_key_epoch: self.epoch,
            wrapped_vault_key_recovery: &wrap,
            recovery_auth_key: &auth,
        }
        .verify(&public_key(&T_SEED), &bytes("proof").try_into().unwrap())
        .expect("a proof by this device's key");
        assert_eq!(v["vault_key_epoch"], self.epoch);
        let again = version == self.version && wrap == self.wrap && auth == self.auth;
        if !again {
            if version != self.version + 1 {
                return json(409, serde_json::json!({ "code": "recovery_code_changed" }));
            }
            (self.version, self.by, self.wrap, self.auth) = (version, Some(device), wrap, auth);
        }
        json(200, self.info())
    }

    fn info(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version, "wrap_hash": wrap_hash(&self.wrap), "saved": true,
            "changed_by": self.by,
            "changed_at": self.by.map(|_| "2026-12-01T00:00:00+00:00"),
        })
    }

    /// `None`: not one of these routes. `Some(None)`: no reply.
    pub(super) fn answer(
        &mut self,
        request: &str,
        body: &[u8],
        bearer: Option<&str>,
    ) -> Option<Option<Reply>> {
        self.seen.extend_from_slice(request.as_bytes());
        self.seen.extend_from_slice(body);
        if request.starts_with("GET /sync/info") {
            let v = if self.old {
                serde_json::json!({ "pairing": 1 })
            } else {
                serde_json::json!({
                    "protocol_version": 1, "min_client_version": "0.0.0", "engine_version": "x",
                    "pairing": 1, "recovery_code": 1,
                })
            };
            return Some(json(200, v));
        }
        let ours = [
            "GET /auth/recovery-code",
            "PUT /auth/recovery-code",
            "POST /auth/password/check",
        ]
        .iter()
        .any(|r| request.starts_with(r));
        if self.bearer.is_some_and(|want| bearer != Some(want))
            && (ours || request.starts_with("GET /devices"))
        {
            return Some(json(401, serde_json::json!({ "code": "unauthorized" })));
        }
        if !ours {
            return None;
        }
        if self.old {
            return Some(Some((404, Vec::new())));
        }
        if request.starts_with("PUT") {
            self.sent.push(body.to_vec());
            let how = if self.puts.is_empty() {
                Put::Handled
            } else {
                self.puts.remove(0)
            };
            return Some(match how {
                Put::Handled => self.put(body),
                Put::ReplyLost => {
                    self.put(body);
                    None
                }
                Put::NotHandled => None,
                Put::Claims(version, this) => {
                    let v: serde_json::Value = serde_json::from_slice(body).unwrap();
                    let wrap = v["wrapped_vault_key_recovery"].as_str().unwrap();
                    let mut answer = self.info();
                    answer["version"] = version.into();
                    answer["changed_by"] = Uuid::from_u128(1).to_string().into();
                    if this {
                        answer["wrap_hash"] = wrap_hash(&B64.decode(wrap).unwrap()).into();
                    }
                    json(200, answer)
                }
                Put::Refused(status, code) => json(status, serde_json::json!({ "code": code })),
            });
        }
        if let Some((status, code)) = self.refuse_reads {
            return Some(json(status, serde_json::json!({ "code": code })));
        }
        if request.starts_with("GET") {
            return Some(json(200, self.info()));
        }
        let v: serde_json::Value = serde_json::from_slice(body).unwrap();
        if v["auth_key"] != self.password.0.as_str() && !self.any_password {
            return Some(json(403, serde_json::json!({ "code": "wrong_password" })));
        }
        Some(json(
            200,
            serde_json::json!({ "wrapped_vault_key_password": B64.encode(&self.password.1) }),
        ))
    }
}

// ----- The device -----

type Shared = Arc<Mutex<Relay>>;

/// This device, signed in, with nothing remembered and no fingerprint reader. A second device
/// is on the list.
fn device_with(codes: Codes) -> Shared {
    let mut list = first_list();
    list.counter += 1;
    list.devices.push(RosterDeviceEntry {
        label: "Kitchen\u{202E}PC".into(),
        ..entry(2, &N_SEED)
    });
    let (url, relay) = serve(Relay {
        list: Some(signed(&list)),
        recovery: Some(codes),
        ..Default::default()
    });
    trusted_at(&url);
    drop_waiting_code();
    forget_recovery_code_notices(&url, EMAIL).unwrap();
    reader(None);
    store_delete("biometric-set-v1", DELETE_REASON_SIGN_OUT).unwrap();
    relay
}

fn device() -> Shared {
    device_with(Codes::new())
}

fn reader(r: Option<FakeReader>) {
    *READER.lock().unwrap() = r;
}

fn codes<T>(relay: &Shared, f: impl FnOnce(&mut Codes) -> T) -> T {
    f(relay.lock().unwrap().recovery.as_mut().unwrap())
}

async fn new_code() -> String {
    match make(Some(PASSWORD.into())).await {
        Ok(made) => made.recovery_code,
        Err(why) => panic!("no code: {why:?}"),
    }
}

async fn refused(password: Option<&str>) -> Stop {
    match make(password.map(str::to_string)).await {
        Ok(_) => panic!("a code was made"),
        Err(why) => why,
    }
}

fn old_code() -> String {
    data_encoding::BASE32_NOPAD.encode(&OLD_CODE)
}

/// The app was closed: what was in memory is gone.
fn restart() {
    drop_waiting_code();
}

async fn notice() -> Option<RecoveryCodeNotice> {
    status().await.unwrap().notice
}

async fn last_code() -> Option<LastRecoveryCode> {
    status().await.unwrap().last_code
}

async fn problem() -> Stop {
    let status = status().await.unwrap();
    assert_eq!((status.notice, status.changed_at), (None, None));
    status.problem.expect("a problem")
}

fn unknown(why: Stop) -> RecoveryCodeOutcome {
    RecoveryCodeOutcome::Unknown { why }
}

// ----- Making one -----

#[tokio::test]
async fn the_new_code_replaces_the_old_one_only_when_it_is_activated() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let before = status().await.unwrap();
    assert_eq!((before.changed_at, before.notice), (None, None));

    let code = new_code().await;
    assert_eq!(code.len(), 32);
    assert!(status().await.unwrap().waiting);
    codes(&relay, |c| {
        assert!(c.sent.is_empty(), "nothing is replaced yet");
        assert_eq!(c.recovers(&old_code()), Some(KEY));
        assert_eq!(c.recovers(&code), None);
    });

    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| {
        assert_eq!(c.recovers(&old_code()), None);
        assert_eq!(c.recovers(&code), Some(KEY));
    });
    let after = status().await.unwrap();
    assert!(after.changed_at.is_some() && !after.waiting);
    assert_eq!((after.notice, after.last_code), (None, None), "said once");
    assert_eq!(activate().await, RecoveryCodeOutcome::Active, "again");
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));

    // Every code is another one, and one that isn't wanted changes nothing.
    let second = new_code().await;
    assert_ne!(second, code);
    cancel();
    // Nothing here says which code works.
    assert_eq!(activate().await, unknown(Stop::NoCode));
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
    assert_eq!(notice().await, None);
}

#[tokio::test]
async fn after_a_key_change_the_password_is_checked_and_the_code_made_for_that_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut made_before = Codes::new();
    made_before.epoch = 1;
    let relay = device_with(made_before);
    update_session(|s| {
        s.epoch = 1;
        let mut earlier = Keyring::new();
        earlier.add(0, &[1; 32]);
        s.set_keyring(&earlier);
    })
    .unwrap();
    {
        let mut list = first_list();
        (list.counter, list.vault_key_epoch) = (list.counter + 2, 1);
        relay.lock().unwrap().list = Some(signed(&list));
    }
    // The relay still has the password wrap of the key before.
    assert_eq!(refused(Some(PASSWORD)).await, Stop::WrongPassword);

    let stretch = yapstack_crypto::kdf::client_stretch(PASSWORD.as_bytes(), &SALT).unwrap();
    let (_, master) = yapstack_crypto::kdf::split_keys(&stretch);
    let master: [u8; 32] = master.try_into().unwrap();
    let tenant = Uuid::from_u128(TENANT);
    let wrap = seal_vault_key(VaultWrap::Password, &master, &KEY, tenant.as_bytes(), 1).unwrap();
    codes(&relay, |c| c.password.1 = wrap.to_vec());
    let code = new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
}

/// PD1: a fingerprint only with the saved enrolled set, otherwise the account password.
#[tokio::test]
async fn no_code_is_made_without_the_owner_check() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    assert!(!status().await.unwrap().biometrics);
    assert_eq!(refused(None).await, Stop::PasswordNeeded);
    assert_eq!(refused(Some("not it")).await, Stop::WrongPassword);

    // A relay that waves any password through.
    codes(&relay, |c| c.any_password = true);
    assert_eq!(refused(Some("not it")).await, Stop::WrongPassword);
    codes(&relay, |c| c.any_password = false);

    // A reader whose set was never saved, then the password saves it.
    reader(Some(FakeReader {
        set: Some(SET.to_vec()),
        matches: true,
        ..Default::default()
    }));
    assert_eq!(refused(None).await, Stop::PasswordNeeded);
    new_code().await;
    assert!(status().await.unwrap().biometrics);
    assert!(make(None).await.is_ok());

    // No match, and a finger enrolled while the prompt was open.
    let with = |matches, after: Option<&[u8]>| {
        reader(Some(FakeReader {
            set: Some(SET.to_vec()),
            matches,
            set_after_prompt: after.map(<[u8]>::to_vec),
            ..Default::default()
        }));
    };
    with(false, None);
    assert_eq!(refused(None).await, Stop::CheckNotPassed);
    with(true, Some(b"enrolled set two"));
    assert_eq!(refused(None).await, Stop::PasswordNeeded);
    reader(None);
    codes(&relay, |c| assert!(c.sent.is_empty()));
}

/// A device that holds a lost key would make a code that opens nothing useful. The relay's
/// current list is signed by another key, so it stops before it asks for anything.
#[tokio::test]
async fn a_device_with_a_lost_key_makes_no_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let other = [8; 32];
    {
        let mut r = relay.lock().unwrap();
        let list = SignedRoster {
            counter: 6,
            ..r.list.as_ref().unwrap().0.clone()
        };
        let (_, signature, _) = sign_roster_for_upload(&list, &other).unwrap();
        r.list = Some((list, signature));
    }
    assert_eq!(refused(Some(PASSWORD)).await, Stop::KeyMismatch);
    codes(&relay, |c| {
        let seen = String::from_utf8_lossy(&c.seen).into_owned();
        assert!(!seen.contains("/auth/password/check"), "asked for nothing");
    });
    assert!(!status().await.unwrap().waiting);

    // The list is fine, but the password opens another key.
    let relay = device();
    codes(&relay, |c| c.password = wrapped_password(PASSWORD, &other));
    assert_eq!(refused(Some(PASSWORD)).await, Stop::KeyMismatch);
}

/// Waiting or removed, signed out, and a sign-in that expired.
#[tokio::test]
async fn a_device_that_may_not_is_told_why() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    relay.lock().unwrap().list = Some(signed(&SignedRoster {
        counter: 6,
        devices: vec![entry(2, &N_SEED)],
        ..first_list()
    }));
    assert_eq!(refused(Some(PASSWORD)).await, Stop::NotApproved, "removed");

    let relay = device();
    codes(&relay, |c| c.refuse_reads = Some((403, "forbidden")));
    assert_eq!(problem().await, Stop::NotApproved);
    codes(&relay, |c| c.refuse_reads = Some((429, "rate_limited")));
    assert_eq!(refused(Some(PASSWORD)).await, Stop::TooManyTries);

    // An expired token is renewed, once.
    let relay = device();
    relay.lock().unwrap().t_bearer = Some("t-access-2".into());
    codes(&relay, |c| c.bearer = Some("t-access-2"));
    let code = new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
    assert_eq!(relay.lock().unwrap().renewals.len(), 1);

    let relay = device();
    new_code().await;
    codes(&relay, |c| c.bearer = Some("t-access-2"));
    relay.lock().unwrap().refuse_renewal = true;
    assert_eq!(
        activate().await,
        RecoveryCodeOutcome::NotActive {
            why: Stop::SignedOut,
            can_retry: false
        }
    );

    clear_session().unwrap();
    assert_eq!(status().await.unwrap_err(), Stop::SignedOut);
    assert_eq!(refused(Some(PASSWORD)).await, Stop::SignedOut);
}

/// Storage that can't be read while the sign-in is renewed is not a relay out of reach, and it
/// doesn't make the code that was shown void.
#[tokio::test]
async fn a_renewal_without_readable_storage_says_so() {
    if !tests::alone("a_renewal_without_readable_storage_says_so") {
        return;
    }
    let _slot = tests::SESSION_SLOT.lock().await;
    let _relay = device();
    let s = load_session().unwrap().unwrap();
    storage_gate::before_command("sync_activate_recovery_code");
    REFUSE_READS.store(true, Ordering::SeqCst);
    let denied = recovery_code::renew(&s).await.unwrap_err();
    REFUSE_READS.store(false, Ordering::SeqCst);
    storage_gate::before_command("sync_activate_recovery_code");
    clear_session().unwrap();
    assert_eq!(denied, Stop::failed(cache::STORAGE_UNREADABLE));
    assert!(denied.can_retry());
}

#[tokio::test]
async fn a_relay_without_the_route_or_out_of_reach_says_so() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device_with(Codes {
        old: true,
        ..Codes::new()
    });
    assert_eq!(problem().await, Stop::RelayNeedsUpdate);
    assert_eq!(refused(Some(PASSWORD)).await, Stop::RelayNeedsUpdate);

    // Put back to an older version between the two steps.
    codes(&relay, |c| c.old = false);
    let code = new_code().await;
    codes(&relay, |c| c.old = true);
    assert_eq!(
        activate().await,
        RecoveryCodeOutcome::NotActive {
            why: Stop::RelayNeedsUpdate,
            can_retry: false
        }
    );
    codes(&relay, |c| assert_eq!(c.recovers(&code), None));

    // Nothing listens there.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", gone.local_addr().unwrap());
    drop(gone);
    trusted_at(&url);
    assert_eq!(problem().await, Stop::Unreachable);
    assert_eq!(refused(Some(PASSWORD)).await, Stop::Unreachable);
}

// ----- Lost replies, restarts and other devices -----

/// The relay accepted the code and its answer was lost: the same bytes go again and settle it.
#[tokio::test]
async fn a_lost_reply_is_settled_by_sending_the_same_request_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let code = new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost]);
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| {
        assert_eq!(c.sent.len(), 2);
        assert_eq!(c.sent[0], c.sent[1]);
        assert_eq!((c.version, c.recovers(&code)), (1, Some(KEY)));
    });
}

/// No answer at all: the app says it doesn't know, keeps the code, and a later try settles it.
/// A refusal after that doesn't turn "don't know" into "not active".
#[tokio::test]
async fn without_an_answer_it_says_it_does_not_know() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let code = new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    codes(&relay, |c| c.puts = vec![Put::Refused(429, "rate_limited")]);
    assert_eq!(activate().await, unknown(Stop::TooManyTries));
    codes(&relay, |c| c.puts = vec![Put::Refused(502, "")]);
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));

    // Never sent, or refused outright: it isn't active, and the old code works.
    let relay = device();
    let code = new_code().await;
    codes(&relay, |c| c.puts = vec![Put::Refused(429, "rate_limited")]);
    assert_eq!(
        activate().await,
        RecoveryCodeOutcome::NotActive {
            why: Stop::TooManyTries,
            can_retry: true
        }
    );
    codes(&relay, |c| assert_eq!(c.recovers(&old_code()), Some(KEY)));
    codes(&relay, |c| {
        c.puts = vec![Put::Refused(409, "key_epoch_stale")]
    });
    assert_eq!(
        activate().await,
        RecoveryCodeOutcome::NotActive {
            why: Stop::KeyChanged,
            can_retry: false
        }
    );
    // The one from before still counts, this one is gone, and another can be made.
    assert!(!status().await.unwrap().waiting);
    codes(&relay, |c| {
        assert_eq!(c.recovers(&code), None);
        assert_eq!(c.recovers(&old_code()), Some(KEY));
    });
    let another = new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| assert_eq!(c.recovers(&another), Some(KEY)));
}

/// The app closed before the answer: afterwards it says what is proven about the shown code.
#[tokio::test]
async fn after_a_restart_it_says_what_is_proven_about_the_shown_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let not_active = |version| Some(RecoveryCodeNotice::LastCodeNotActive { version });
    let active = |version| Some(RecoveryCodeNotice::LastCodeActive { version });
    let (never_sent, unconfirmed) = (
        Some(LastRecoveryCode::NeverSent),
        Some(LastRecoveryCode::Unconfirmed),
    );

    // Shown, never sent. That is known without the relay too.
    let relay = device();
    new_code().await;
    assert_eq!((last_code().await, notice().await), (never_sent, None));
    restart();
    assert_eq!(
        (last_code().await, notice().await),
        (never_sent, not_active(0))
    );
    codes(&relay, |c| c.refuse_reads = Some((503, "unavailable")));
    assert_eq!(problem().await, Stop::Unreachable);
    assert_eq!(last_code().await, never_sent);
    codes(&relay, |c| c.refuse_reads = None);
    // Another code that is then dropped doesn't take the notice away.
    new_code().await;
    cancel();
    assert_eq!(notice().await, not_active(0));
    dismiss_notice(0).unwrap();
    assert_eq!((last_code().await, notice().await), (None, None));

    // Sent, and nothing arrived. The relay's older version doesn't prove that it never will.
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::NotHandled; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    restart();
    assert_eq!((last_code().await, notice().await), (unconfirmed, None));
    assert_eq!(activate().await, unknown(Stop::NoCode));
    dismiss_notice(0).unwrap();
    assert_eq!(last_code().await, unconfirmed, "kept until it is settled");
    codes(&relay, |c| c.refuse_reads = Some((503, "unavailable")));
    assert_eq!(problem().await, Stop::Unreachable);
    assert_eq!(last_code().await, unconfirmed);
    codes(&relay, |c| c.refuse_reads = None);

    // Then it arrives after all.
    codes(&relay, |c| {
        let late = c.sent[0].clone();
        c.put(&late);
    });
    assert_eq!((last_code().await, notice().await), (None, active(1)));
    dismiss_notice(1).unwrap();
    assert_eq!((last_code().await, notice().await), (None, None));

    // Accepted without an answer, and then another device replaced it.
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    codes(&relay, |c| c.replaced_by(2));
    restart();
    assert!(matches!(
        notice().await,
        Some(RecoveryCodeNotice::ChangedElsewhere { version: 3, .. })
    ));
    dismiss_notice(3).unwrap();
    assert_eq!((last_code().await, notice().await), (None, None));
}

/// The first code was accepted without an answer. The second was made and never sent.
#[tokio::test]
async fn an_unconfirmed_code_is_not_forgotten_when_another_is_made() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let earlier = Some(RecoveryCodeNotice::EarlierCodeActive { version: 1 });
    let relay = device();
    let first = new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    new_code().await;
    restart();
    codes(&relay, |c| assert_eq!(c.recovers(&first), Some(KEY)));
    assert_eq!(activate().await, unknown(Stop::NoCode));
    codes(&relay, |c| c.refuse_reads = Some((503, "unavailable")));
    assert_eq!(last_code().await, Some(LastRecoveryCode::Unconfirmed));
    codes(&relay, |c| c.refuse_reads = None);
    assert_eq!(
        (last_code().await, notice().await),
        (Some(LastRecoveryCode::NeverSent), earlier)
    );
    dismiss_notice(1).unwrap();
    assert_eq!((last_code().await, notice().await), (None, None));

    // The second is cancelled instead: the first is the last one again.
    let relay = device();
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    activate().await;
    new_code().await;
    cancel();
    assert_eq!(
        (last_code().await, notice().await),
        (
            None,
            Some(RecoveryCodeNotice::LastCodeActive { version: 1 })
        )
    );

    // The first hasn't arrived yet: nothing is said about either.
    let relay = device();
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::NotHandled; 3]);
    activate().await;
    new_code().await;
    restart();
    assert_eq!(
        (last_code().await, notice().await),
        (Some(LastRecoveryCode::Unconfirmed), None)
    );
}

/// An old card is dismissed after a new code became active here.
#[tokio::test]
async fn dismissing_an_old_notice_does_not_undo_the_new_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    codes(&relay, |c| c.replaced_by(2));
    assert!(notice().await.is_some());
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    dismiss_notice(1).unwrap();
    assert_eq!((last_code().await, notice().await), (None, None));
}

/// The person was told what became of the first code while the second waited. Dropping the
/// second doesn't bring the first back as one that was never sent.
#[tokio::test]
async fn dropping_a_code_does_not_bring_back_a_settled_one() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (replaced, refused) in [(false, false), (false, true), (true, false)] {
        let relay = device();
        new_code().await;
        codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
        assert_eq!(activate().await, unknown(Stop::Unreachable));
        if replaced {
            // The first never counted: another device took its version.
            codes(&relay, |c| {
                c.version = 0;
                c.replaced_by(2);
            });
        }
        new_code().await;
        assert!(notice().await.is_some());
        dismiss_notice(1).unwrap();
        if refused {
            codes(&relay, |c| {
                c.puts = vec![Put::Refused(409, "key_epoch_stale")]
            });
            assert!(matches!(
                activate().await,
                RecoveryCodeOutcome::NotActive { .. }
            ));
        } else {
            cancel();
        }
        assert_eq!((last_code().await, notice().await), (None, None));
    }
}

/// A relay was restored while a later code was unconfirmed. The next active code settles that.
#[tokio::test]
async fn an_active_code_settles_every_earlier_one() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    codes(&relay, |c| c.replaced_by(2));
    codes(&relay, |c| c.replaced_by(2));
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::NotHandled; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    codes(&relay, |c| c.version = 0);
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    assert_eq!((last_code().await, notice().await), (None, None));
}

/// Two codes were sent under one version. The relay's answer names the one that counts.
#[tokio::test]
async fn of_two_codes_sent_under_one_version_it_names_the_right_one() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    for _ in 0..2 {
        new_code().await;
        codes(&relay, |c| c.puts = vec![Put::NotHandled; 3]);
        assert_eq!(activate().await, unknown(Stop::Unreachable));
        restart();
    }
    codes(&relay, |c| {
        let first = c.sent[0].clone();
        c.put(&first);
    });
    assert_eq!(
        (last_code().await, notice().await),
        (
            None,
            Some(RecoveryCodeNotice::EarlierCodeActive { version: 1 })
        )
    );
    // The next one settles it.
    let code = new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
    assert_eq!(last_code().await, None);
}

/// Cancelled while the request is on its way, and its answer is lost: the record of it was there
/// first.
#[tokio::test]
async fn cancelling_while_it_is_sent_keeps_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let code = new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    relay.lock().unwrap().hold = Some(("PUT /auth/recovery-code", Duration::from_millis(300)));
    let cancelled = async {
        while !relay.lock().unwrap().held {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cancel();
    };
    let (outcome, ()) = tokio::join!(activate(), cancelled);
    assert_eq!(outcome, unknown(Stop::Unreachable));
    codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
    assert_eq!(
        notice().await,
        Some(RecoveryCodeNotice::LastCodeActive { version: 1 })
    );
}

/// Signed out with a sent code unsettled: nothing is claimed, and it is still so afterwards.
#[tokio::test]
async fn signing_out_does_not_settle_a_sent_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::NotHandled; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    let session = load_session().unwrap().unwrap();
    clear_session().unwrap();
    drop_waiting_code();
    assert_eq!(activate().await, unknown(Stop::SignedOut));
    store_session(&session).unwrap();
    assert_eq!(activate().await, unknown(Stop::NoCode));
    assert_eq!(last_code().await, Some(LastRecoveryCode::Unconfirmed));
}

/// A 200 counts only as the relay's answer about this code.
#[tokio::test]
async fn a_success_that_is_not_about_this_code_proves_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for answer in [
        Put::Claims(0, true),
        Put::Claims(2, true),
        Put::Claims(1, false),
        Put::Refused(200, ""),
        // Error pages from something in between.
        Put::Refused(502, "bad_gateway"),
        Put::Refused(404, "page"),
    ] {
        let relay = device();
        let code = new_code().await;
        codes(&relay, |c| c.puts = vec![answer; 3]);
        assert!(matches!(
            activate().await,
            RecoveryCodeOutcome::Unknown { .. }
        ));
        assert_eq!(last_code().await, Some(LastRecoveryCode::Unconfirmed));
        assert_eq!(activate().await, RecoveryCodeOutcome::Active);
        codes(&relay, |c| assert_eq!(c.recovers(&code), Some(KEY)));
    }
}

/// The relay was restored from a backup: an earlier code counts again, and that is said.
#[tokio::test]
async fn a_relay_that_went_back_is_said_until_dismissed() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    let backup = codes(&relay, |c| (c.wrap.clone(), c.auth.clone()));
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    assert_eq!(notice().await, None);
    let restore = |c: &mut Codes| {
        (c.version, c.by) = (1, Some(Uuid::from_u128(1)));
        (c.wrap, c.auth) = backup.clone();
    };
    codes(&relay, restore);
    assert_eq!(
        notice().await,
        Some(RecoveryCodeNotice::WentBack { version: 1 })
    );
    dismiss_notice(1).unwrap();
    assert_eq!(notice().await, None);
    // Restored, and another device reached the version this one knows, before anyone looked.
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    codes(&relay, restore);
    codes(&relay, |c| c.replaced_by(2));
    assert!(matches!(
        notice().await,
        Some(RecoveryCodeNotice::ChangedElsewhere { version: 2, .. })
    ));

    // The same with a code whose answer was lost: the version is its own, the code isn't.
    let relay = device();
    new_code().await;
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    assert_eq!(activate().await, unknown(Stop::Unreachable));
    codes(&relay, |c| {
        c.version = 0;
        c.replaced_by(2);
    });
    assert!(matches!(
        notice().await,
        Some(RecoveryCodeNotice::ChangedElsewhere { version: 1, .. })
    ));
    assert_eq!(last_code().await, None);
}

/// The page asks while a code is being made active, and the older answer comes in last.
#[tokio::test]
async fn an_answer_from_before_the_change_is_no_notice() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    new_code().await;
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    new_code().await;
    relay.lock().unwrap().hold = Some(("GET /auth/recovery-code", Duration::from_millis(500)));
    let switched = async {
        while !relay.lock().unwrap().held {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        activate().await
    };
    let (asked, outcome) = tokio::join!(status(), switched);
    assert_eq!(outcome, RecoveryCodeOutcome::Active);
    assert_eq!(asked.unwrap().notice, None);
    assert_eq!(notice().await, None);
}

/// A device that is new to the account doesn't announce a change from before it joined, and
/// does announce the next one. One that knew the account announces what it missed.
#[tokio::test]
async fn a_new_device_announces_only_later_changes() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    codes(&relay, |c| c.replaced_by(2));
    let list = relay.lock().unwrap().list.clone().unwrap().0;
    let sign_in = || {
        let session = load_session().unwrap().unwrap();
        saved_list::store_signed_in(&session, &list, false).unwrap();
        session.server_url
    };

    let url = sign_in();
    assert!(notice().await.is_some(), "it knew the account");

    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    sign_in();
    // Sync starts, and another device replaces the code before anyone opens the page.
    device_notices::read_list().await.unwrap();
    codes(&relay, |c| c.replaced_by(2));
    assert_eq!(
        notice().await,
        Some(RecoveryCodeNotice::ChangedElsewhere {
            device: Some("KitchenPC".into()),
            version: 2,
            key_changed: false
        })
    );
    dismiss_notice(2).unwrap();
    // Signing in again is not joining again.
    codes(&relay, |c| c.replaced_by(2));
    sign_in();
    assert!(notice().await.is_some());

    // Without the read at the start, the first look at the page remembers it.
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    sign_in();
    assert_eq!(notice().await, None);
}

/// Two devices at once: the loser is told that its code never counts, and who was first.
#[tokio::test]
async fn the_loser_of_two_is_told_who_was_first() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let code = new_code().await;
    codes(&relay, |c| c.replaced_by(2));
    assert_eq!(
        activate().await,
        RecoveryCodeOutcome::Replaced {
            device: Some("KitchenPC".into()),
            this_device: false
        }
    );
    codes(&relay, |c| assert_eq!(c.recovers(&code), None));
    assert_eq!(notice().await, None, "said once");
    assert!(!status().await.unwrap().waiting);
}

/// A code changed on another device is said on this one until it is dismissed.
#[tokio::test]
async fn a_change_on_another_device_is_said_until_dismissed() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    assert_eq!(notice().await, None);
    codes(&relay, |c| c.replaced_by(2));
    let said = |device: Option<&str>, version| {
        Some(RecoveryCodeNotice::ChangedElsewhere {
            device: device.map(str::to_string),
            version,
            key_changed: false,
        })
    };
    assert_eq!(notice().await, said(Some("KitchenPC"), 1));
    assert_eq!(notice().await, said(Some("KitchenPC"), 1));
    dismiss_notice(1).unwrap();
    assert_eq!(notice().await, None);
    // By a device that isn't on the list any more.
    codes(&relay, |c| c.replaced_by(3));
    assert_eq!(notice().await, said(None, 2));
}

/// A key change replaces the code too, so both are said, once.
#[tokio::test]
async fn a_key_changed_with_the_code_is_said_too() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    let key_changed = || async {
        match notice().await {
            Some(RecoveryCodeNotice::ChangedElsewhere { key_changed, .. }) => Some(key_changed),
            _ => None,
        }
    };
    codes(&relay, |c| c.replaced_by(2));
    assert_eq!(key_changed().await, Some(false));
    update_session(|s| s.epoch = 1).unwrap();
    assert_eq!(key_changed().await, Some(true));
    dismiss_notice(1).unwrap();
    assert_eq!(key_changed().await, None);
    codes(&relay, |c| c.replaced_by(2));
    assert_eq!(key_changed().await, Some(false), "the same key as before");

    // The name the screen reads.
    let notice = RecoveryCodeNotice::ChangedElsewhere {
        device: None,
        version: 2,
        key_changed: true,
    };
    let sent = serde_json::to_value(notice).unwrap();
    assert_eq!(sent["keyChanged"], true);

    // What an earlier version saved has no epoch.
    let saved: yapstack_sync_client::recovery_record::Record =
        serde_json::from_str(r#"{"known":"First","shown":null,"sent":[],"told":null}"#).unwrap();
    assert_eq!(saved.known_epoch, 0);
}

/// A code belongs to the sign-in it was made in.
#[tokio::test]
async fn a_code_does_not_outlive_its_sign_in() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = device();
    new_code().await;
    update_session(|s| s.vault_key_b64 = B64.encode([8; 32])).unwrap();
    assert!(matches!(
        activate().await,
        RecoveryCodeOutcome::NotActive {
            why: Stop::NoCode,
            ..
        }
    ));
    codes(&relay, |c| assert!(c.sent.is_empty()));
}

// ----- Where the code goes -----

/// The code, and what is derived from it, is in no stored entry, no log line and, apart from
/// the one field the relay hashes, nothing that is sent.
#[tokio::test]
async fn the_code_is_not_stored_logged_or_sent() {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let _slot = tests::SESSION_SLOT.lock().await;
    let lines = Lines::default();
    let to = lines.clone();
    let _logging = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || to.clone())
            .finish(),
    );
    let relay = device();
    let code = new_code().await;
    let mut stored = std::fs::read(dev_store_path()).unwrap();
    codes(&relay, |c| c.puts = vec![Put::ReplyLost; 3]);
    activate().await;
    stored.extend(std::fs::read(dev_store_path()).unwrap());
    codes(&relay, |c| {
        c.puts = vec![Put::Refused(400, "bad_request"); 3];
    });
    let said = format!("{:?}", activate().await);
    let log = lines.0.lock().unwrap().clone();
    assert!(!log.is_empty(), "the log is read");

    let raw: [u8; 20] = data_encoding::BASE32_NOPAD
        .decode(code.as_bytes())
        .unwrap()
        .try_into()
        .unwrap();
    let (key, auth) = recovery_key_and_auth(&raw);
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let has = |text: &[u8], form: &str| String::from_utf8_lossy(text).contains(form);
    let sent = codes(&relay, |c| c.seen.clone());
    assert!(
        has(&sent, &B64.encode(auth)),
        "sent once, for the relay to hash"
    );
    for form in [code, hex(&raw), B64.encode(raw), hex(&key), B64.encode(key)] {
        for (place, text) in [("store", &stored), ("log", &log), ("requests", &sent)] {
            assert!(!has(text, &form), "in the {place}");
        }
        assert!(!said.contains(&form));
    }
    for form in [hex(&auth), B64.encode(auth)] {
        assert!(!has(&stored, &form) && !has(&log, &form) && !said.contains(&form));
    }
}

// ----- Against a real relay -----

/// The whole of it with this app's own sign-up, recovery and password change, against a real
/// relay and Postgres: `YAPSTACK_TEST_RELAY_URL=http://127.0.0.1:<port> cargo test
/// -p yapstack-desktop --features sync -- --ignored recovers_against_a_real_relay`.
#[tokio::test]
#[ignore = "requires a relay via YAPSTACK_TEST_RELAY_URL"]
async fn a_new_code_recovers_against_a_real_relay() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let url = std::env::var("YAPSTACK_TEST_RELAY_URL").expect("YAPSTACK_TEST_RELAY_URL");
    let email = format!("code-{}@example.test", Uuid::new_v4());
    // As on a computer that never had an account.
    let new_computer = || {
        drop_waiting_code();
        let _ = clear_session();
        store_delete(KEYCHAIN_ACCOUNT_IDENTITY, DELETE_REASON_SIGN_OUT).unwrap();
        reset_cache_for_test();
    };
    reader(None);
    new_computer();
    let first = sync_signup(SignupArgs {
        server_url: url.clone(),
        email: email.clone(),
        password: PASSWORD.into(),
    })
    .await
    .unwrap()
    .recovery_code;
    let original = load_session().unwrap().unwrap();
    let vault_key = original.vault_key().unwrap();

    assert_eq!(refused(Some("not it")).await, Stop::WrongPassword);
    let code = new_code().await;
    sync_recover(url.clone(), email.clone(), first.clone())
        .await
        .expect("the first code works until the new one is active");
    assert_eq!(activate().await, RecoveryCodeOutcome::Active);
    assert!(status().await.unwrap().changed_at.is_some());

    new_computer();
    assert!(sync_recover(url.clone(), email.clone(), first)
        .await
        .is_err());
    sync_recover(url.clone(), email.clone(), code)
        .await
        .expect("the new code recovers");
    let recovered = load_session().unwrap().unwrap();
    assert_ne!(recovered.client_id, original.client_id, "a new device");
    assert_eq!(recovered.vault_key().unwrap(), vault_key);
    sync_change_password(None, "a new password".into())
        .await
        .expect("a new password without the old one");
    sync_login_begin(url.clone(), email.clone()).await.unwrap();
    sync_login_finish("a new password".into()).await.unwrap();
    assert_eq!(
        load_session().unwrap().unwrap().vault_key().unwrap(),
        vault_key
    );
    new_computer();
}

/// The same app against a relay from before this: a clear answer, and nothing changes.
#[tokio::test]
#[ignore = "requires an older relay via YAPSTACK_TEST_OLD_RELAY_URL"]
async fn a_real_older_relay_is_reported_as_one_that_needs_an_update() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let url = std::env::var("YAPSTACK_TEST_OLD_RELAY_URL").expect("YAPSTACK_TEST_OLD_RELAY_URL");
    let _ = clear_session();
    store_delete(KEYCHAIN_ACCOUNT_IDENTITY, DELETE_REASON_SIGN_OUT).unwrap();
    let email = format!("code-{}@example.test", Uuid::new_v4());
    let code = sync_signup(SignupArgs {
        server_url: url.clone(),
        email: email.clone(),
        password: PASSWORD.into(),
    })
    .await
    .unwrap()
    .recovery_code;
    assert_eq!(problem().await, Stop::RelayNeedsUpdate);
    assert_eq!(refused(Some(PASSWORD)).await, Stop::RelayNeedsUpdate);
    sync_recover(url, email, code).await.unwrap();
    let _ = clear_session();
    store_delete(KEYCHAIN_ACCOUNT_IDENTITY, DELETE_REASON_SIGN_OUT).unwrap();
}
