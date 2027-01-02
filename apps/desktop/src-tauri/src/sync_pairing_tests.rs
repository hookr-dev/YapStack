//! Pairing between two devices in one process, through a relay that keeps the mailbox and the
//! pairing routes in memory and answers whatever a test tells it to.

use super::pairing::*;
use super::pairing_staged::{self, load_staged};
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use yapstack_common::auth::RosterFetchResponse;
use yapstack_crypto::pairing as pc;
use zeroize::Zeroizing;

const KEY: [u8; 32] = [9; 32];
const EMAIL: &str = "pairing@example.test";
const SALT: [u8; 16] = [3; 16];
const TENANT: u128 = 77;
/// T's device key seed.
const T_SEED: [u8; 32] = [1; 32];
/// N's.
const N_SEED: [u8; 32] = [2; 32];
const N_ID: u128 = 2;

fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

fn entry(id: u128, seed: &[u8; 32]) -> RosterDeviceEntry {
    RosterDeviceEntry {
        client_id: Uuid::from_u128(id),
        ed25519_pub: B64.encode(public_key(seed)),
        label: format!("Device {id}"),
        added_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn first_list() -> SignedRoster {
    SignedRoster {
        version: 1,
        tenant_id: Uuid::from_u128(TENANT),
        vault_key_epoch: 0,
        counter: 4,
        devices: vec![entry(1, &T_SEED)],
    }
}

/// What the relay answers to an upload that adds a device.
#[derive(Clone, Copy)]
enum Answer {
    Accept,
    /// Another device's list was stored first.
    Changed,
    /// No reply, and stored only once the relay served its list `late_reads` more times.
    Late,
    /// The late upload arrived first, so this one is refused.
    AfterLate,
    /// Stored with another name in it, under the signature that was sent. No reply.
    Altered,
    /// Stored, and the reply never arrives.
    ReplyLost,
    /// Stored, and a proxy in front of the relay answers with this status.
    StoredBehindProxy(u16),
    /// Not stored, and answered with this status.
    Broken(u16),
    Code(&'static str),
    /// Another device stored a list without this device first.
    ChangedWithout(u128),
}

/// Sees every request before the relay does and may answer it. `Some(None)` is no reply.
type Hook = Box<dyn FnMut(&mut Relay, &str, &[u8]) -> Option<Option<Reply>> + Send>;

#[derive(Default)]
struct Relay {
    hook: Option<Hook>,
    /// Every access token it was sent.
    bearers: std::collections::HashSet<String>,
    /// How many it got.
    requests: usize,
    list: Option<(SignedRoster, String)>,
    slots: HashMap<u8, Vec<u8>>,
    open: bool,
    cancelled: bool,
    answers: Vec<Answer>,
    late: Option<(SignedRoster, String)>,
    late_reads: usize,
    /// Another device adds one to the late list as soon as that is stored.
    late_built_on: bool,
    /// T's access token runs out when it uploads: from then on `/devices/roster` takes only
    /// `t_bearer`.
    runs_out_at_upload: bool,
    ran_out: bool,
    /// With the 401 for that, T's password storage stops answering.
    storage_fails_at_upload: bool,
    uploads: Vec<serde_json::Value>,
    signed_out: Vec<String>,
    /// Changes what `pair/finish` answers.
    finish_salt: Option<[u8; 16]>,
    finish_keyring: Option<String>,
    /// The relay serves this list at `pair/finish` instead of the one it holds.
    finish_list: Option<SignedRoster>,
    /// The relay serves a newer list at `pair/finish`, with N still on it.
    finish_newer: bool,
    /// `POST /pair/session` is redirected.
    redirect: bool,
    /// `/sync/info` answers without `pairing`, as a relay that needs an update.
    info_without_pairing: bool,
    /// `/sync/info` answers with this status, when not 0.
    info_status: u16,
    /// Slot whose message is replaced by this many bytes.
    oversized: Option<(u8, usize)>,
    /// The only access token T's slots accept (the old one ran out).
    t_bearer: Option<String>,
    /// How often `pair/finish` was called.
    finishes: usize,
    /// `pair/finish` answers this many times that it is busy, with this `Retry-After`.
    busy: usize,
    retry_after: Option<u64>,
    /// When it did, by pairing's clock.
    busy_at: Vec<Instant>,
    /// What `pair/finish` answers for the tenant and the email, if not the account's.
    finish_tenant: Option<u128>,
    finish_email: Option<&'static str>,
    /// The relay ignores `DELETE /pair/session`, as a dishonest one could.
    keep_open: bool,
    /// The reply to the request starting with this line is held back this long; `held` is
    /// set when the request arrives.
    hold: Option<(&'static str, Duration)>,
    held: bool,
    /// Refresh tokens presented to `/auth/refresh`.
    renewals: Vec<String>,
    /// `/auth/refresh` answers 401.
    refuse_renewal: bool,
    /// `/auth/refresh` closes the connection without an answer.
    renewal_unreachable: bool,
    /// The `auth_key` that `/pair/password` accepts, and the wrap it returns.
    password: Option<(String, Vec<u8>)>,
    /// `/pair/password` returns the wrap for any `auth_key`, as a dishonest relay could.
    any_password: bool,
    /// `/pair/password` always answers this status and code.
    password_reply: Option<(u16, &'static str)>,
    password_tries: usize,
    /// What `GET /account/keys` answers, `Some(None)` for no reply. Without it the relay has no such
    /// route and can't change keys.
    keys: Option<Option<Reply>>,
    /// The recovery-code routes, for the tests of that.
    recovery: Option<recovery_code::Codes>,
}

fn signed(roster: &SignedRoster) -> (SignedRoster, String) {
    let (_, signature, _) = sign_roster_for_upload(roster, &KEY).unwrap();
    (roster.clone(), signature)
}

type Reply = (u16, Vec<u8>);

fn json(status: u16, v: serde_json::Value) -> Option<Reply> {
    Some((status, v.to_string().into_bytes()))
}

impl Relay {
    fn late_arrives(&mut self) {
        self.list = self.late.take();
        if self.late_built_on {
            let mut other = self.list.as_ref().unwrap().0.clone();
            other.counter += 1;
            other.devices.push(entry(9, &[9; 32]));
            self.list = Some(signed(&other));
        }
    }

    fn answer(&mut self, request: &str, body: &[u8]) -> Option<Reply> {
        self.answer_as(request, body, None)
    }

    fn answer_as(&mut self, request: &str, body: &[u8], bearer: Option<&str>) -> Option<Reply> {
        self.requests += 1;
        self.bearers.extend(bearer.map(str::to_string));
        if let Some(mut hook) = self.hook.take() {
            let reply = hook(self, request, body);
            self.hook = Some(hook);
            if let Some(reply) = reply {
                return reply;
            }
        }
        if let Some(reply) = self
            .recovery
            .as_mut()
            .and_then(|codes| codes.answer(request, body, bearer))
        {
            return reply;
        }
        let slot = request
            .split("slot=")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .and_then(|s| s.parse::<u8>().ok());
        let list_json = |l: &(SignedRoster, String)| {
            serde_json::json!({
                "device_list": l.0, "signature": l.1,
                "counter": l.0.counter, "vault_key_epoch": 0,
            })
        };
        if request.starts_with("POST /auth/signup") {
            json(
                200,
                serde_json::json!({
                    "access_token": "signup-access", "refresh_token": "signup-refresh",
                    "tenant_id": Uuid::from_u128(79),
                }),
            )
        } else if request.starts_with("GET /sync/info") {
            if self.info_status != 0 {
                json(
                    self.info_status,
                    serde_json::json!({ "error": "unavailable" }),
                )
            } else {
                let mut info = serde_json::json!({
                    "protocol_version": 2, "engine_version": "0", "pairing": 1,
                    "key_rotation": u32::from(self.keys.is_some()),
                });
                if self.info_without_pairing {
                    info.as_object_mut().unwrap().remove("pairing");
                }
                json(200, info)
            }
        } else if let ("GET /account/keys", Some(reply)) =
            (request.split('?').next().unwrap_or_default(), &self.keys)
        {
            reply.clone()
        } else if request.starts_with("POST /elsewhere") {
            self.open = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("POST /pair/session") {
            if self.redirect {
                return Some((308, Vec::new()));
            }
            if self.t_bearer.is_some() && bearer != self.t_bearer.as_deref() {
                return json(401, serde_json::json!({ "code": "unauthorized" }));
            }
            self.open = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("DELETE /pair/session") {
            if self.keep_open {
                return json(200, serde_json::json!({ "status": "ok" }));
            }
            self.open = false;
            self.cancelled = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("PUT /pair/message") {
            let slot = slot.unwrap();
            if let Some(want) = &self.t_bearer {
                if matches!(slot, 2 | 4 | 5) && bearer != Some(want.as_str()) {
                    return json(401, serde_json::json!({ "code": "unauthorized" }));
                }
            }
            match self.slots.get(&slot) {
                Some(there) if there.as_slice() != body => {
                    json(409, serde_json::json!({ "code": "already_written" }))
                }
                _ => {
                    self.slots.insert(slot, body.to_vec());
                    json(200, serde_json::json!({ "status": "ok" }))
                }
            }
        } else if request.starts_with("GET /pair/message") {
            if !self.open {
                return json(404, serde_json::json!({}));
            }
            let slot = slot.unwrap();
            if let Some((s, n)) = self.oversized {
                if s == slot && self.slots.contains_key(&slot) {
                    return Some((200, vec![0; n]));
                }
            }
            match self.slots.get(&slot) {
                Some(m) => Some((200, m.clone())),
                None => Some((204, Vec::new())),
            }
        } else if request.starts_with("GET /devices ") {
            // The device index, from the signed list: every member active.
            let devices: Vec<serde_json::Value> = self
                .list
                .as_ref()
                .map(|l| {
                    l.0.devices
                        .iter()
                        .map(|d| {
                            serde_json::json!({
                                "client_id": d.client_id, "ed25519_pub": d.ed25519_pub,
                                "label": d.label, "status": "active", "added_at": d.added_at,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json(200, serde_json::json!({ "devices": devices }))
        } else if request.contains(" /devices/roster")
            && {
                self.ran_out |= self.runs_out_at_upload && request.starts_with("PUT");
                self.ran_out
            }
            && bearer != self.t_bearer.as_deref()
        {
            if self.storage_fails_at_upload {
                REFUSE_READS.store(true, Ordering::SeqCst);
            }
            json(401, serde_json::json!({ "code": "unauthorized" }))
        } else if request.starts_with("GET /devices/roster") {
            if self.late.is_some() {
                match self.late_reads.checked_sub(1) {
                    Some(left) => self.late_reads = left,
                    None => self.late_arrives(),
                }
            }
            json(200, list_json(self.list.as_ref().unwrap()))
        } else if request.starts_with("PUT /devices/roster") {
            let sent: serde_json::Value = serde_json::from_slice(body).unwrap();
            self.uploads.push(sent.clone());
            let stored: SignedRoster = serde_json::from_value(sent["device_list"].clone()).unwrap();
            let signature = sent["signature"].as_str().unwrap().to_string();
            let answer = if self.answers.is_empty() {
                Answer::Accept
            } else {
                self.answers.remove(0)
            };
            match answer {
                Answer::Accept => {
                    self.list = Some((stored, signature));
                    json(
                        200,
                        serde_json::json!({ "counter": 0, "vault_key_epoch": 0 }),
                    )
                }
                Answer::Late => {
                    self.late = Some((stored, signature));
                    None
                }
                Answer::AfterLate => {
                    self.late_arrives();
                    json(409, serde_json::json!({ "code": "conflict" }))
                }
                Answer::Altered => {
                    let mut altered = stored;
                    altered.devices[0].label = "Another name".into();
                    self.list = Some((altered, signature));
                    None
                }
                Answer::ReplyLost => {
                    self.list = Some((stored, signature));
                    None
                }
                Answer::StoredBehindProxy(status) => {
                    self.list = Some((stored, signature));
                    json(status, serde_json::json!({}))
                }
                Answer::Broken(status) => json(status, serde_json::json!({})),
                Answer::Changed => {
                    // Another device added device 9 first.
                    let mut other = self.list.as_ref().unwrap().0.clone();
                    other.counter += 1;
                    other.devices.push(entry(9, &[9; 32]));
                    self.list = Some(signed(&other));
                    json(409, serde_json::json!({ "code": "conflict" }))
                }
                Answer::Code(code) => json(409, serde_json::json!({ "code": code })),
                Answer::ChangedWithout(id) => {
                    let mut other = self.list.as_ref().unwrap().0.clone();
                    other.counter += 1;
                    other.devices.retain(|d| d.client_id != Uuid::from_u128(id));
                    self.list = Some(signed(&other));
                    json(409, serde_json::json!({ "code": "conflict" }))
                }
            }
        } else if request.starts_with("POST /auth/pair/finish") {
            self.finishes += 1;
            if let Some(left) = self.busy.checked_sub(1) {
                self.busy = left;
                self.busy_at.push(now());
                return json(429, serde_json::json!({ "code": "rate_limited" }));
            }
            let (list, signature) = match &self.finish_list {
                Some(l) => signed(l),
                None if self.finish_newer => {
                    let mut newer = self.list.clone().unwrap().0;
                    newer.counter += 1;
                    newer.devices.push(entry(9, &[9; 32]));
                    signed(&newer)
                }
                None => self.list.clone().unwrap(),
            };
            json(
                200,
                serde_json::json!({
                    "access_token": "n-access", "refresh_token": "n-refresh",
                    "tenant_id": Uuid::from_u128(self.finish_tenant.unwrap_or(TENANT)),
                    "email": self.finish_email.unwrap_or(EMAIL),
                    "salt_enc": B64.encode(self.finish_salt.unwrap_or(SALT)),
                    "device_list": list, "signature": signature,
                    "wrapped_keyring": self.finish_keyring,
                }),
            )
        } else if request.starts_with("POST /pair/password") {
            self.password_tries += 1;
            if let Some((status, code)) = self.password_reply {
                return json(status, serde_json::json!({ "code": code }));
            }
            if !self.open {
                return json(404, serde_json::json!({}));
            }
            // As the relay does: the token first, then the password.
            if let Some(want) = &self.t_bearer {
                if bearer != Some(want.as_str()) {
                    return json(401, serde_json::json!({ "code": "unauthorized" }));
                }
            }
            let sent: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            let Some((auth_key, wrap)) = &self.password else {
                return json(403, serde_json::json!({ "code": "wrong_password" }));
            };
            if !self.any_password && sent["auth_key"].as_str() != Some(auth_key.as_str()) {
                return json(403, serde_json::json!({ "code": "wrong_password" }));
            }
            json(
                200,
                serde_json::json!({ "wrapped_vault_key_password": B64.encode(wrap) }),
            )
        } else if request.starts_with("POST /auth/refresh") {
            let sent: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            self.renewals.push(
                sent["refresh_token"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
            if self.renewal_unreachable {
                return None;
            }
            if self.refuse_renewal {
                return json(401, serde_json::json!({ "code": "unauthorized" }));
            }
            // T's token is renewed to the one T's slots accept.
            let access = self.t_bearer.clone().unwrap_or_else(|| "t-access".into());
            json(
                200,
                serde_json::json!({
                    "access_token": access, "refresh_token": "t-refresh-2",
                    "tenant_id": Uuid::from_u128(TENANT),
                }),
            )
        } else if request.starts_with("POST /auth/sign-out") {
            let sent: serde_json::Value = serde_json::from_slice(body).unwrap();
            self.signed_out
                .push(sent["refresh_token"].as_str().unwrap().to_string());
            json(200, serde_json::json!({}))
        } else {
            json(404, serde_json::json!({}))
        }
    }
}

fn serve(relay: Relay) -> (String, Arc<Mutex<Relay>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let relay = Arc::new(Mutex::new(relay));
    let shared = relay.clone();
    let base = url.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let shared = shared.clone();
            let base = base.clone();
            std::thread::spawn(move || {
                let mut sock = BufReader::new(sock.unwrap());
                let (mut request, mut length) = (String::new(), 0);
                let mut bearer: Option<String> = None;
                if sock.read_line(&mut request).is_err() {
                    return;
                }
                loop {
                    let mut line = String::new();
                    if sock.read_line(&mut line).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some(b) = line.to_lowercase().strip_prefix("authorization: bearer ") {
                        bearer = Some(b.trim().to_string());
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                if sock.read_exact(&mut body).is_err() {
                    return;
                }
                let (reply, hold, retry_after) = {
                    let mut relay = shared.lock().unwrap();
                    let reply = relay.answer_as(&request, &body, bearer.as_deref());
                    let hold = relay
                        .hold
                        .filter(|(line, _)| request.starts_with(line))
                        .map(|(_, d)| d);
                    if hold.is_some() {
                        relay.held = true;
                    }
                    (reply, hold, relay.retry_after)
                };
                if let Some(hold) = hold {
                    std::thread::sleep(hold);
                }
                let Some((status, bytes)) = reply else {
                    return;
                };
                // A redirect to the same relay, and a long message sent without saying how long.
                let head = if status == 308 {
                    format!("location: {base}/elsewhere\r\ncontent-length: 0\r\n")
                } else if bytes.len() > pc::MAX_MESSAGE_BYTES {
                    String::new()
                } else {
                    format!("content-length: {}\r\n", bytes.len())
                };
                let head = match retry_after.filter(|_| status == 429) {
                    Some(seconds) => format!("retry-after: {seconds}\r\n{head}"),
                    None => head,
                };
                let _ = write!(
                    sock.get_mut(),
                    "HTTP/1.1 {status} X\r\n{head}connection: close\r\n\r\n"
                );
                let _ = sock.get_mut().write_all(&bytes);
            });
        }
    });
    (url, relay)
}

/// T, signed in with sync on, at `url`.
fn trusted_at(url: &str) {
    let list = first_list();
    let s = Session {
        server_url: url.into(),
        email: EMAIL.into(),
        vault_key_b64: B64.encode(KEY),
        epoch: 0,
        tenant_id: Uuid::from_u128(TENANT),
        bearer: "t-access".into(),
        refresh_token: Some("t-refresh".into()),
        device_fingerprint: Some(sha256_fingerprint(&public_key(&T_SEED))),
        sync_enabled: true,
        client_id: Uuid::from_u128(1),
        device_sk_b64: B64.encode(T_SEED),
        salt_enc_b64: Some(B64.encode(SALT)),
        roster_counter: list.counter as i64,
        roster_fingerprint: Some(sign_roster_for_upload(&list, &KEY).unwrap().2),
        keyring_b64: None,
    };
    store_session(&s).unwrap();
    let _ = pairing_staged::delete_staged();
    saved_list::clear_account_anchor(url, EMAIL).unwrap();
    saved_list::store_anchor(&s, Some(&list)).unwrap();
}

/// N pairs with an id and key made for this pairing.
fn n_identity() -> PairingIdentity {
    PairingIdentity {
        seed: Zeroizing::new(N_SEED),
        client_id: Uuid::from_u128(N_ID),
        existed: false,
        started_with: None,
    }
}

fn relay_with_list() -> Relay {
    Relay {
        list: Some(signed(&first_list())),
        ..Default::default()
    }
}

async fn wait_trusted(want: impl Fn(&TrustedPairingDto) -> bool) -> TrustedPairingDto {
    for _ in 0..200 {
        if let Some(s) = trusted_status().await {
            if want(&s) {
                return s;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("T never got there: {:?}", trusted_status().await);
}

async fn wait_new(want: impl Fn(&NewPairingDto) -> bool) -> NewPairingDto {
    for _ in 0..200 {
        if let Some(s) = new_status().await {
            if want(&s) {
                return s;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("N never got there: {:?}", new_status().await);
}

/// T opens Add device, and N reads its code and starts.
async fn start_both(url: &str) -> ([u8; 16], tokio::task::JoinHandle<Result<Flow, PairStop>>) {
    forget_pairings().await;
    let address = pc::RelayAddress::from_saved(url).unwrap();
    let TrustedPairingDto::Showing { code, .. } = start_trusted_at(address).await.unwrap() else {
        panic!("no code")
    };
    let code = pc::PairingCode::parse(&code).unwrap();
    let session_id = *code.session_id();
    begin_new(session_id).await;
    let mailbox = Mailbox::new(url, &session_id, false).unwrap();
    let n = tokio::spawn(async move {
        new_flow(
            code,
            &mailbox,
            Instant::now() + SESSION_LIMIT,
            session_id,
            n_identity(),
            "Kitchen\u{202E}PC".into(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .await
    });
    (session_id, n)
}

/// The same, until N shows the number.
async fn until_number(
    url: &str,
) -> (
    String,
    [u8; 16],
    tokio::task::JoinHandle<Result<Flow, PairStop>>,
) {
    let (session_id, n) = start_both(url).await;
    let NewPairingDto::Showing { number, .. } =
        wait_new(|s| matches!(s, NewPairingDto::Showing { .. })).await
    else {
        unreachable!()
    };
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    (number, session_id, n)
}

fn checked(session_id: [u8; 16]) -> IdentityChecked {
    IdentityChecked::for_test(session_id, public_key(&N_SEED))
}

#[tokio::test]
async fn two_computers_pair() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;

    // Not four digits: not a try.
    assert_eq!(
        compare_number("12").await.unwrap_err(),
        "Type the four digits."
    );
    let at = compare_number(&number).await.unwrap();
    assert_eq!(
        at,
        TrustedPairingDto::Checking {
            name: "KitchenPC".into()
        }
    );

    // The identity check is for this session and this device's key only.
    assert!(add_device(IdentityChecked::for_test(session_id, [7; 32]))
        .await
        .is_err());
    assert!(relay.lock().unwrap().uploads.is_empty());

    let added = add_device(checked(session_id)).await.unwrap();
    assert!(matches!(&added, TrustedPairingDto::Added { name, .. } if name == "KitchenPC"));

    let Ok(Flow::Staged(q)) = n.await.unwrap() else {
        panic!("N didn't join")
    };
    assert_eq!((q.number, q.name.as_str()), (number.clone(), "KitchenPC"));
    // Staged, not published: a signed-out device to everything but the question.
    let staged = load_staged().unwrap().expect("staged");
    assert!(!staged.confirmed);
    assert_eq!(staged.session.email, EMAIL);
    assert_eq!(staged.session.bearer, "n-access");
    assert_eq!(staged.number, number);
    assert!(staged
        .roster
        .devices
        .iter()
        .any(|d| d.client_id == Uuid::from_u128(N_ID)
            && d.ed25519_pub == B64.encode(public_key(&N_SEED))));
    wait_trusted(|s| matches!(s, TrustedPairingDto::Added { finished: true, .. })).await;

    // The upload: one list, counter + 1, N added with the key from the channel, and an
    // enrolment proof the relay can check.
    let upload = relay.lock().unwrap().uploads[0].clone();
    let stored: SignedRoster = serde_json::from_value(upload["device_list"].clone()).unwrap();
    assert_eq!(stored.counter, 5);
    assert_eq!(
        upload["paired_device"]["client_id"],
        Uuid::from_u128(N_ID).to_string()
    );
    let handshake: [u8; 32] = B64
        .decode(upload["pair_handshake"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let proof: [u8; 64] = B64
        .decode(upload["enrol_proof"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let signature: [u8; 64] = B64
        .decode(upload["signature"].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap();
    let canonical = roster::canonical_bytes(&stored).unwrap();
    let digest: [u8; 32] = <sha2::Sha256 as sha2::Digest>::digest(&canonical).into();
    let claim = pc::EnrolClaim {
        session_id: &session_id,
        handshake_hash: &handshake,
        tenant_id: &TENANT.to_be_bytes(),
        approver_client_id: &1u128.to_be_bytes(),
        client_id: &N_ID.to_be_bytes(),
        public_key: &public_key(&N_SEED),
        roster_digest: &digest,
        roster_signature: &signature,
    };
    assert!(pc::verify_enrol_proof(&public_key(&T_SEED), &claim, &proof).is_ok());

    // T saved the list it uploaded and the number beside the device.
    let s = load_session().unwrap().unwrap();
    assert_eq!(s.roster_counter, 5);
    let fingerprint = sha256_fingerprint(&public_key(&N_SEED));
    let numbers = paired_numbers(&s);
    let saved = numbers.iter().find(|n| n.fingerprint == fingerprint);
    assert_eq!(saved.map(|n| n.number.as_str()), Some(number.as_str()));
    // The device list shows the number beside that device, and beside no other.
    let status = sync_status().await.unwrap();
    let listed: Vec<_> = status
        .roster
        .iter()
        .map(|d| (d.fingerprint.clone(), d.paired_number.clone()))
        .collect();
    assert!(listed.len() >= 2);
    for (fp, paired) in listed {
        let want = (fp == fingerprint).then(|| number.clone());
        assert_eq!(paired, want);
    }
    clear_session().unwrap();
}

#[tokio::test]
async fn a_wrong_number_ends_the_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    let wrong = format!("{:04}", (number.parse::<u32>().unwrap() + 1) % 10_000);
    let at = compare_number(&wrong).await.unwrap();
    assert!(matches!(at, TrustedPairingDto::Stopped { reason } if reason.contains("didn't match")));
    // One try.
    assert!(compare_number(&number).await.is_err());
    assert!(add_device(checked(session_id)).await.is_err());
    for _ in 0..100 {
        if relay.lock().unwrap().cancelled {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(relay.lock().unwrap().cancelled);
    assert!(relay.lock().unwrap().uploads.is_empty());
    assert!(n.await.unwrap().is_err());
    clear_session().unwrap();
}

#[tokio::test]
async fn a_device_of_another_account_is_told_so() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().answers = vec![Answer::Code("device_other_account")];
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    assert_eq!(
        add_device(checked(session_id)).await.unwrap(),
        TrustedPairingDto::OtherAccount
    );
    assert!(matches!(n.await.unwrap(), Ok(Flow::OtherAccount)));
    assert_eq!(load_session().unwrap().unwrap().roster_counter, 4);
    clear_session().unwrap();
}

#[tokio::test]
async fn a_list_that_changed_is_read_again_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().answers = vec![Answer::Changed];
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    assert!(matches!(
        add_device(checked(session_id)).await.unwrap(),
        TrustedPairingDto::Added { .. }
    ));
    let uploads = relay.lock().unwrap().uploads.clone();
    assert_eq!(uploads.len(), 2);
    let second: SignedRoster = serde_json::from_value(uploads[1]["device_list"].clone()).unwrap();
    assert_eq!(second.counter, 6, "built on the other device's list");
    assert!(second
        .devices
        .iter()
        .any(|d| d.client_id == Uuid::from_u128(9)));
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));

    // Twice: it stops.
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().answers = vec![Answer::Changed, Answer::Changed];
    trusted_at(&url);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    assert!(matches!(
        add_device(checked(session_id)).await.unwrap(),
        TrustedPairingDto::Stopped { .. }
    ));
    assert_eq!(relay.lock().unwrap().uploads.len(), 2);
    clear_session().unwrap();
}

#[tokio::test]
async fn a_lost_reply_is_checked_against_the_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (answers, uploads) in [
        (vec![Answer::ReplyLost], 1),
        (vec![Answer::StoredBehindProxy(502)], 1),
        (vec![Answer::StoredBehindProxy(524)], 1),
        (vec![Answer::Broken(503)], 2),
    ] {
        let (url, relay) = serve(relay_with_list());
        relay.lock().unwrap().answers = answers;
        trusted_at(&url);
        let (number, session_id, n) = until_number(&url).await;
        compare_number(&number).await.unwrap();
        assert!(matches!(
            add_device(checked(session_id)).await.unwrap(),
            TrustedPairingDto::Added { .. }
        ));
        assert_eq!(relay.lock().unwrap().uploads.len(), uploads);
        assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    }

    // Not stored either time: the relay did refuse it.
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().answers = vec![Answer::Broken(502), Answer::Broken(502)];
    trusted_at(&url);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    match add_device(checked(session_id)).await.unwrap() {
        TrustedPairingDto::Stopped { reason, .. } => {
            assert!(reason.starts_with("Your Relay refused to add"), "{reason}")
        }
        _ => panic!("it wasn't added"),
    }
    assert_eq!(relay.lock().unwrap().uploads.len(), 2);
    clear_session().unwrap();
}

/// Pairs up to the identity check, then adds the device with the relay changed by `change`.
async fn added_with(
    change: impl FnOnce(&mut Relay),
) -> (
    TrustedPairingDto,
    Arc<Mutex<Relay>>,
    tokio::task::JoinHandle<Result<Flow, PairStop>>,
) {
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    change(&mut relay.lock().unwrap());
    let at = add_device(checked(session_id)).await.unwrap();
    (at, relay, n)
}

/// The first upload arrives after its answer was given up on, and the relay refuses the second.
/// The pairing goes on with the first, whose signature the grant then carries.
#[tokio::test]
async fn an_upload_that_arrives_late_still_counts() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (second, late_reads, counters) in [
        // Both were built on the same list.
        (Answer::AfterLate, 9, [5, 5]),
        // The second was built on the first, which used up the pairing's permission.
        (Answer::Code("pair_session_ended"), 1, [5, 6]),
    ] {
        let (at, relay, n) = added_with(|relay| {
            relay.answers = vec![Answer::Late, second];
            relay.late_reads = late_reads;
            // Long enough that the two lists give the device another time.
            relay.hold = Some(("GET /devices/roster", Duration::from_millis(1100)));
        })
        .await;
        if let TrustedPairingDto::Stopped { reason } = &at {
            panic!("{counters:?}: {reason}");
        }
        assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
        let (uploads, list) = {
            let r = relay.lock().unwrap();
            (r.uploads.clone(), r.list.clone().unwrap())
        };
        assert_eq!(uploads.len(), 2);
        assert_eq!(
            [0, 1].map(|i| uploads[i]["counter"].as_u64().unwrap()),
            counters
        );
        assert_ne!(uploads[0]["signature"], uploads[1]["signature"]);
        assert_eq!(uploads[0]["signature"], list.1.as_str());
        let saved = load_session().unwrap().unwrap();
        assert_eq!(
            (saved.roster_counter, saved.roster_fingerprint),
            (5, Some(sign_roster_for_upload(&list.0, &KEY).unwrap().2))
        );
        // The new device compares the grant's signature with the list the relay serves.
        assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    }
    clear_session().unwrap();
}

/// A list that isn't one T sent, byte for byte, gets no grant, even if the new device is on it.
#[tokio::test]
async fn a_list_that_is_not_ours_gets_no_grant() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let no_grant = |at: TrustedPairingDto, relay: &Arc<Mutex<Relay>>, says: Option<&str>| {
        let TrustedPairingDto::Stopped { reason } = &at else {
            panic!("{at:?}")
        };
        if let Some(says) = says {
            assert_eq!(reason, says);
        }
        assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
    };
    // Another device's list on top of the late one.
    for (second, late_reads, says) in [
        (Answer::AfterLate, 9, "Pairing stopped. Make a new code."),
        (
            Answer::Code("pair_session_ended"),
            1,
            "Pairing took too long. Make a new code.",
        ),
    ] {
        let (at, relay, _n) = added_with(|relay| {
            relay.answers = vec![Answer::Late, second];
            relay.late_reads = late_reads;
            relay.late_built_on = true;
        })
        .await;
        no_grant(at, &relay, Some(says));
        assert_eq!(relay.lock().unwrap().uploads.len(), 2);
    }
    // Our signature on a list with something else in it.
    let (at, relay, _n) = added_with(|relay| relay.answers = vec![Answer::Altered]).await;
    no_grant(at, &relay, None);
    assert_eq!(relay.lock().unwrap().uploads.len(), 1);
    clear_session().unwrap();
}

/// The relay serves a newer list for T's second upload, and then T's first one again.
#[tokio::test]
async fn an_older_list_than_the_last_checked_gets_no_grant() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (at, relay, n) = added_with(|relay| {
        let (mut reads, mut first) = (0, None);
        relay.hook = Some(Box::new(move |relay, request, body| {
            if request.starts_with("GET /devices/roster") {
                reads += 1;
                // T's base, the check of its first upload, the base of its second, the check of
                // that.
                relay.list = Some(match reads {
                    1 | 2 => signed(&first_list()),
                    3 => signed(&SignedRoster {
                        counter: 6,
                        ..first_list()
                    }),
                    _ => first.clone().expect("the first upload"),
                });
            } else if request.starts_with("PUT /devices/roster") {
                if first.is_some() {
                    let gone = serde_json::json!({ "code": "pair_device_removed" });
                    return Some(json(409, gone));
                }
                let sent: serde_json::Value = serde_json::from_slice(body).unwrap();
                let list = serde_json::from_value(sent["device_list"].clone()).unwrap();
                first = Some((list, sent["signature"].as_str().unwrap().to_string()));
                return Some(None);
            }
            None
        }));
    })
    .await;
    let TrustedPairingDto::Stopped { reason } = &at else {
        panic!("{at:?}")
    };
    assert!(reason.starts_with("That device was removed"), "{reason}");
    assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
    assert_eq!(load_session().unwrap().unwrap().roster_counter, 6);
    n.abort();
    clear_session().unwrap();
}

/// The person signs out, or in to another relay or account, while the upload is on its way. T
/// stops, and the new sign-in's token is neither sent nor renewed.
#[tokio::test]
async fn a_sign_in_that_changes_during_the_upload_stops_it() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for to in ["nothing", "another relay", "another account"] {
        for (what, reply) in [
            ("stored", json(200, serde_json::json!({}))),
            ("lost", None),
            ("refused", json(401, serde_json::json!({}))),
        ] {
            let (elsewhere, other) = serve(relay_with_list());
            let (at, relay, n) = added_with(|relay| {
                relay.hook = Some(Box::new(move |relay, request, body| {
                    if !request.starts_with("PUT /devices/roster") {
                        return None;
                    }
                    relay.uploads.push(serde_json::from_slice(body).unwrap());
                    // Nobody has the new sign-in's token, so a request with it is refused.
                    relay.ran_out = true;
                    if to == "nothing" {
                        clear_session().unwrap();
                        return Some(reply.clone());
                    }
                    let mut s = load_session().unwrap().unwrap();
                    s.bearer = "new-access".into();
                    s.refresh_token = Some("new-refresh".into());
                    // One thing differs, so each is told apart on its own.
                    if to == "another relay" {
                        s.server_url = elsewhere.clone();
                    } else {
                        s.tenant_id = Uuid::from_u128(5);
                    }
                    store_session(&s).unwrap();
                    Some(reply.clone())
                }));
            })
            .await;
            let TrustedPairingDto::Stopped { reason } = &at else {
                panic!("{to}, {what}: {at:?}")
            };
            assert_eq!(reason, SIGN_IN_EXPIRED, "{to}, {what}");
            let relay = relay.lock().unwrap();
            assert_eq!(relay.uploads.len(), 1, "{to}, {what}");
            assert!(!relay.slots.contains_key(&5), "{to}, {what}: no M5");
            assert!(relay.renewals.is_empty(), "{to}, {what}");
            assert!(!relay.bearers.contains("new-access"), "{to}, {what}");
            assert_eq!(other.lock().unwrap().requests, 0, "{to}, {what}");
            n.abort();
        }
    }
    clear_session().unwrap();
}

/// What counts as one of T's own uploads when it reads the list again. Each case but the first
/// differs in one thing, and all of them are among the lists T sent unless it says otherwise.
#[test]
fn only_an_exact_list_with_both_devices_counts_as_arrived() {
    fn sent(roster: &SignedRoster, key: &[u8; 32]) -> SentList {
        let canonical = yapstack_crypto::roster::canonical_bytes(roster).unwrap();
        SentList {
            roster: roster.clone(),
            signature: yapstack_crypto::sign::sign_roster(key, &canonical),
            digest: <sha2::Sha256 as sha2::Digest>::digest(&canonical).into(),
            fingerprint: sha256_fingerprint(&canonical),
        }
    }
    let serve = |list: &SentList| RosterFetchResponse {
        device_list: serde_json::to_value(&list.roster).unwrap(),
        signature: B64.encode(list.signature),
        counter: list.roster.counter as i64,
        vault_key_epoch: 0,
    };
    let device = pc::PairedDevice {
        client_id: *Uuid::from_u128(N_ID).as_bytes(),
        public_key: public_key(&N_SEED),
        name: "KitchenPC".into(),
        platform: "macos".into(),
    };
    let session = Session {
        client_id: Uuid::from_u128(1),
        device_sk_b64: B64.encode(T_SEED),
        ..yapstack_sync_client::test_support::sample_session()
    };
    let took = |sent: &[SentList], served: &RosterFetchResponse| {
        arrived(sent, served, &session, &KEY, &device)
    };
    let with = |devices: Vec<RosterDeviceEntry>| SignedRoster {
        counter: 5,
        devices,
        ..first_list()
    };
    let (t, n) = (entry(1, &T_SEED), entry(N_ID, &N_SEED));

    let ours = sent(&with(vec![t.clone(), n.clone()]), &KEY);
    let later = sent(
        &SignedRoster {
            counter: 6,
            ..ours.roster.clone()
        },
        &KEY,
    );
    let both = [ours.clone(), later];
    for list in &both {
        let found = took(&both, &serve(list)).expect("one of ours");
        assert_eq!(
            (found.signature, found.digest),
            (list.signature, list.digest)
        );
        assert_eq!(found.roster.counter, list.roster.counter);
        assert_eq!(found.fingerprint, list.fingerprint);
    }

    assert!(
        took(&[], &serve(&ours)).is_none(),
        "not sent in this pairing"
    );
    let mut served = serve(&ours);
    served.counter = 6;
    assert!(took(&both, &served).is_none(), "the relay's own counter");
    let mut served = serve(&ours);
    served.device_list["devices"][0]["label"] = "Another name".into();
    assert!(took(&both, &served).is_none(), "our signature, other bytes");

    // T has checked the second one since, and the relay serves the first.
    let newer = Session {
        roster_counter: 6,
        ..session.clone()
    };
    let took_with_newer = |list| arrived(&both, &serve(list), &newer, &KEY, &device);
    assert!(took_with_newer(&both[0]).is_none(), "an older list");
    assert!(took_with_newer(&both[1]).is_some());

    let refused = |why: &str, roster: SignedRoster, key: &[u8; 32]| {
        let list = sent(&roster, key);
        let served = serve(&list);
        assert!(took(&[list], &served).is_none(), "{why}");
    };
    refused("another vault key", ours.roster.clone(), &[7; 32]);
    refused("without the device", with(vec![t.clone()]), &KEY);
    refused(
        "the device under another key",
        with(vec![t.clone(), entry(N_ID, &[8; 32])]),
        &KEY,
    );
    refused(
        "its key under another id",
        with(vec![t.clone(), entry(40, &N_SEED)]),
        &KEY,
    );
    refused(
        "the device twice",
        with(vec![t, n.clone(), entry(40, &N_SEED)]),
        &KEY,
    );
    refused("without T", with(vec![n.clone()]), &KEY);
    refused(
        "T under another key",
        with(vec![entry(1, &[8; 32]), n]),
        &KEY,
    );
}

/// The upload renewed the access token and its reply was lost: the list is read with the new one.
#[tokio::test]
async fn a_lost_reply_after_a_renewal_is_checked_with_the_new_token() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (at, relay, n) = added_with(|relay| {
        relay.t_bearer = Some("t-access-2".into());
        relay.runs_out_at_upload = true;
        relay.answers = vec![Answer::ReplyLost];
    })
    .await;
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    assert_eq!(relay.lock().unwrap().uploads.len(), 1);
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    clear_session().unwrap();
}

#[tokio::test]
async fn the_new_device_holds_the_relay_to_the_grant() {
    let _slot = tests::SESSION_SLOT.lock().await;
    // Another salt.
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().finish_salt = Some([4; 16]);
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    assert!(n.await.unwrap().is_err());
    assert_eq!(
        relay.lock().unwrap().signed_out,
        ["n-refresh"],
        "its sign-in is ended"
    );

    // Another list: the one from before the upload, validly signed.
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().finish_list = Some(first_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    assert!(n.await.unwrap().is_err());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);

    // A newer list, validly signed and still with N on it: not the one in the grant.
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().finish_newer = true;
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    assert!(n.await.unwrap().is_err());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    clear_session().unwrap();
}

#[tokio::test]
async fn trusted_refuses_when_it_is_not_on_its_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut other = first_list();
    other.devices = vec![entry(1, &[5; 32])];
    let (url, relay) = serve(Relay {
        list: Some(signed(&other)),
        ..Default::default()
    });
    trusted_at(&url);
    {
        // The anchor holds this list, so it is read without a refusal.
        let s = load_session().unwrap().unwrap();
        saved_list::clear_account_anchor(&url, EMAIL).unwrap();
        let mut s2 = s.clone();
        s2.roster_fingerprint = Some(sign_roster_for_upload(&other, &KEY).unwrap().2);
        store_session(&s2).unwrap();
        saved_list::store_anchor(&s2, Some(&other)).unwrap();
    }
    forget_pairings().await;
    let error = start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
        .await
        .unwrap_err();
    assert!(
        error.contains("isn't on your signed device list"),
        "{error}"
    );
    assert!(!relay.lock().unwrap().open, "no session opened");
    clear_session().unwrap();
}

#[tokio::test]
async fn pairing_follows_no_redirect() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().redirect = true;
    trusted_at(&url);
    forget_pairings().await;
    assert!(
        start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
            .await
            .is_err()
    );
    assert!(!relay.lock().unwrap().open, "the redirect wasn't followed");
    clear_session().unwrap();
}

#[tokio::test]
async fn a_message_over_four_kib_is_not_read() {
    // Holds the slot so no test moves the pairing clock meanwhile.
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        open: true,
        oversized: Some((3, pc::MAX_MESSAGE_BYTES + 1)),
        ..Default::default()
    });
    relay.lock().unwrap().slots.insert(3, vec![1]);
    relay
        .lock()
        .unwrap()
        .slots
        .insert(4, vec![1; pc::MAX_MESSAGE_BYTES]);
    let mailbox = Mailbox::new(&url, &[8; 16], false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(mailbox.read(3, deadline).await.is_err());
    assert_eq!(
        mailbox.read(4, deadline).await.unwrap().len(),
        pc::MAX_MESSAGE_BYTES
    );
}

#[tokio::test]
async fn a_code_is_used_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    forget_pairings().await;
    clear_session().unwrap();
    let (url, _relay) = serve(relay_with_list());
    let waiting = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    let text = waiting.code().to_text();
    assert!(matches!(
        read_code(&text).await.unwrap(),
        NewPairingDto::Read { .. }
    ));
    remember_session(waiting.code().session_id()).unwrap();
    let error = read_code(&text).await.unwrap_err();
    assert!(error.contains("used already"), "{error}");

    // Only while signed out.
    trusted_at(&url);
    let fresh = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    assert!(read_code(&fresh.code().to_text())
        .await
        .unwrap_err()
        .contains("already signed in"));
    clear_session().unwrap();
}

#[test]
fn a_code_needs_an_address_another_computer_can_reach() {
    assert!(code_address("https://relay.example.com").is_ok());
    for bad in [
        "http://localhost:18080",
        "http://127.0.0.1:18080",
        "http://[::1]:18080",
        "https://user:pw@relay.example.com",
    ] {
        assert!(code_address(bad).is_err(), "{bad}");
    }
}

#[test]
fn names_are_cleaned_the_same_way_on_both_devices() {
    assert_eq!(shown_device_name("Kitchen\u{202E}PC"), "KitchenPC");
    assert_eq!(shown_device_name("a\u{2066}b\u{200F}c\u{0007}"), "abc");
    assert_eq!(shown_device_name(" \u{200B}\u{FEFF} "), "Unnamed device");
    assert_eq!(shown_device_name(""), "Unnamed device");
}

#[tokio::test]
async fn an_id_listed_with_another_key_stops_before_the_number() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_pairings().await;
    let TrustedPairingDto::Showing { code, .. } =
        start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
            .await
            .unwrap()
    else {
        panic!("no code")
    };
    let code = pc::PairingCode::parse(&code).unwrap();
    let session_id = *code.session_id();
    begin_new(session_id).await;
    let mailbox = Mailbox::new(&url, &session_id, false).unwrap();
    // N claims T's own id, with another key.
    let n = tokio::spawn(async move {
        new_flow(
            code,
            &mailbox,
            Instant::now() + Duration::from_secs(5),
            session_id,
            PairingIdentity {
                seed: Zeroizing::new(N_SEED),
                client_id: Uuid::from_u128(1),
                existed: true,
                started_with: Some(Uuid::from_u128(1)),
            },
            "Kitchen PC".into(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .await
    });
    let at = wait_trusted(|s| matches!(s, TrustedPairingDto::Stopped { .. })).await;
    assert!(matches!(at, TrustedPairingDto::Stopped { .. }));
    assert!(
        !relay.lock().unwrap().slots.contains_key(&4),
        "no M4, so no number"
    );
    assert!(n.await.unwrap().is_err());
    clear_session().unwrap();
}

// ----- Renewed tokens, leaving part-way, and the remaining checks -----

fn trusted_with(url: &str, list: &SignedRoster) {
    trusted_at(url);
    let mut s = load_session().unwrap().unwrap();
    s.roster_counter = list.counter as i64;
    s.roster_fingerprint = Some(sign_roster_for_upload(list, &KEY).unwrap().2);
    store_session(&s).unwrap();
    saved_list::clear_account_anchor(url, EMAIL).unwrap();
    saved_list::store_anchor(&s, Some(list)).unwrap();
}

#[tokio::test]
async fn removed_meanwhile_stops_the_retry() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut list = first_list();
    list.devices.push(entry(N_ID, &N_SEED));
    let (url, relay) = serve(Relay {
        list: Some(signed(&list)),
        answers: vec![Answer::ChangedWithout(N_ID)],
        ..Default::default()
    });
    trusted_with(&url, &list);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    let at = add_device(checked(session_id)).await.unwrap();
    assert!(
        matches!(&at, TrustedPairingDto::Stopped { reason } if reason.contains("removed")),
        "{at:?}"
    );
    assert_eq!(relay.lock().unwrap().uploads.len(), 1);
    clear_session().unwrap();
}

/// Leaving the pairing screen on N stops it: it doesn't sign in, doesn't tell T that setup
/// finished, and holds no sign-in at the relay.
#[tokio::test]
async fn leaving_on_the_new_device_stops_it() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_pairings().await;
    let TrustedPairingDto::Showing { code, .. } =
        start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
            .await
            .unwrap()
    else {
        panic!("no code")
    };
    let t_session = load_session().unwrap().unwrap();
    // N is signed out (the same process stands in for both computers).
    clear_session().unwrap();
    read_code(&code).await.unwrap();
    accept_relay().await.unwrap();
    let NewPairingDto::Showing { number, .. } =
        wait_new(|s| matches!(s, NewPairingDto::Showing { .. })).await
    else {
        unreachable!()
    };
    store_session(&t_session).unwrap();
    cancel_new().await;
    assert!(new_status().await.is_none());
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    {
        let r = relay.lock().unwrap();
        assert_eq!(r.finishes, 0, "N didn't sign in");
        assert!(!r.slots.contains_key(&6), "no M6");
    }
    assert!(matches!(
        trusted_status().await,
        Some(TrustedPairingDto::Added {
            finished: false,
            not_finished: false,
            ..
        })
    ));
    // T stops waiting for M6 at the time limit, and says setup didn't finish (step 13).
    skew_clock(SESSION_LIMIT * 2);
    wait_trusted(|s| {
        matches!(
            s,
            TrustedPairingDto::Added {
                finished: false,
                not_finished: true,
                ..
            }
        )
    })
    .await;
    skew_clock(Duration::ZERO);
    cancel_trusted().await;
    clear_session().unwrap();
}

/// What `/sync/info` says about pairing: offered, an answer without it, or no answer.
#[tokio::test]
async fn the_relay_says_whether_it_pairs() {
    use super::pairing::{pairing_offer, PairingOfferDto};
    let (url, relay) = serve(relay_with_list());
    assert_eq!(pairing_offer(&url).await, PairingOfferDto::Offered);
    relay.lock().unwrap().info_without_pairing = true;
    assert_eq!(pairing_offer(&url).await, PairingOfferDto::NotOffered);
    relay.lock().unwrap().info_status = 503;
    assert_eq!(pairing_offer(&url).await, PairingOfferDto::Unreachable);
    // Nothing listens on port 9 here.
    assert_eq!(
        pairing_offer("http://127.0.0.1:9").await,
        PairingOfferDto::Unreachable
    );
}

#[tokio::test]
async fn a_chunked_message_over_four_kib_is_not_read() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let mut sock = sock.unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n"
            );
            for _ in 0..5 {
                let _ = write!(sock, "400\r\n");
                let _ = sock.write_all(&[7u8; 0x400]);
                let _ = write!(sock, "\r\n");
                let _ = sock.flush();
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = write!(sock, "0\r\n\r\n");
        }
    });
    let mailbox = Mailbox::new(&url, &[8; 16], false).unwrap();
    let r = mailbox
        .read(3, Instant::now() + Duration::from_secs(5))
        .await;
    assert!(r.is_err());
}

#[tokio::test]
async fn an_access_token_renewed_during_the_session_is_used() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    // T's access token runs out and the sync drain renews it, as it does every 15 minutes.
    let mut s = load_session().unwrap().unwrap();
    s.bearer = "t-access-2".into();
    store_session(&s).unwrap();
    relay.lock().unwrap().t_bearer = Some("t-access-2".into());
    compare_number(&number).await.unwrap();
    let at = add_device(checked(session_id)).await.unwrap();
    let (listed, granted) = {
        let r = relay.lock().unwrap();
        let listed = r
            .list
            .as_ref()
            .unwrap()
            .0
            .devices
            .iter()
            .any(|d| d.client_id == Uuid::from_u128(N_ID));
        (listed, r.slots.contains_key(&5))
    };
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    assert!(listed && granted);
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    clear_session().unwrap();
}

/// The five minutes also bound comparing and the upload, by the pairing clock.
#[tokio::test]
async fn the_time_limit_holds_for_the_number_and_the_upload() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, _, _n) = until_number(&url).await;
    skew_clock(SESSION_LIMIT);
    let at = compare_number(&number).await.unwrap();
    skew_clock(Duration::ZERO);
    assert!(matches!(at, TrustedPairingDto::Stopped { .. }), "{at:?}");

    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    skew_clock(SESSION_LIMIT);
    let at = add_device(checked(session_id)).await.unwrap();
    skew_clock(Duration::ZERO);
    assert!(matches!(at, TrustedPairingDto::Stopped { .. }), "{at:?}");
    assert!(
        relay.lock().unwrap().uploads.is_empty(),
        "nothing uploaded late"
    );
    clear_session().unwrap();
}

/// Closing Add device once the upload is on its way: the relay takes the new list, the new
/// device still gets M5, and then T ends.
#[tokio::test]
async fn closing_while_adding_lets_the_add_finish() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.hold = Some(("PUT /devices/roster", Duration::from_millis(1000)));
    let (url, relay) = serve(r);
    trusted_at(&url);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    let add = tokio::spawn(add_device(checked(session_id)));
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(relay.lock().unwrap().held, "the upload is on its way");
    cancel_trusted().await;
    let at = add.await.unwrap().unwrap();
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    assert!(relay.lock().unwrap().slots.contains_key(&5), "M5 went");
    assert!(trusted_status().await.is_none(), "T ended after M5");
    cancel_trusted().await;
    forget_pairings().await;
    clear_session().unwrap();
}

/// Closing Add device while the upload is on its way, and the relay says the device belongs
/// to another account: T ends, but the session stays open so the new device reads the refusal.
#[tokio::test]
async fn closing_while_adding_still_lets_the_refusal_be_read() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.answers = vec![Answer::Code("device_other_account")];
    r.hold = Some(("PUT /devices/roster", Duration::from_millis(1000)));
    let (url, relay) = serve(r);
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    let add = tokio::spawn(add_device(checked(session_id)));
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(relay.lock().unwrap().held, "the upload is on its way");
    cancel_trusted().await;
    let at = add.await.unwrap().unwrap();
    assert_eq!(at, TrustedPairingDto::OtherAccount);
    assert!(trusted_status().await.is_none(), "T ended");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!relay.lock().unwrap().cancelled, "the session stays open");
    assert!(matches!(n.await.unwrap(), Ok(Flow::OtherAccount)));
    forget_pairings().await;
    clear_session().unwrap();
}

/// Closing Add device before the upload: nothing is uploaded, and T ends (§15.4).
#[tokio::test]
async fn closing_before_the_upload_stops_the_add() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    relay.lock().unwrap().hold = Some(("GET /devices/roster", Duration::from_millis(1000)));
    let add = tokio::spawn(add_device(checked(session_id)));
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        relay.lock().unwrap().held,
        "T reads the list before it uploads"
    );
    cancel_trusted().await;
    let at = add.await.unwrap().unwrap();
    assert!(matches!(at, TrustedPairingDto::Stopped { .. }), "{at:?}");
    assert!(relay.lock().unwrap().uploads.is_empty(), "nothing uploaded");
    assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
    assert!(trusted_status().await.is_none(), "T ended");
    forget_pairings().await;
    clear_session().unwrap();
}

/// T without its account salt says so when Add device opens, before anything is uploaded.
#[tokio::test]
async fn trusted_without_its_salt_stops_before_the_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let mut s = load_session().unwrap().unwrap();
    s.salt_enc_b64 = None;
    store_session(&s).unwrap();
    forget_pairings().await;
    let err = start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
        .await
        .expect_err("no code without the salt");
    assert!(err.contains("couldn't be read. Sign in again"), "{err}");
    assert!(!relay.lock().unwrap().open, "no session opened");
    clear_session().unwrap();
}

/// The numbers kept beside paired devices fit in one Windows credential however many devices
/// were paired; the most recent stay.
#[test]
fn many_paired_numbers_still_fit() {
    let numbers: Vec<PairedNumber> = (0..200)
        .map(|i| PairedNumber {
            fingerprint: sha256_fingerprint(&[i as u8, (i >> 8) as u8]),
            number: format!("{:04}", i % 10_000),
        })
        .collect();
    let json = paired_numbers_json(numbers.clone()).unwrap();
    assert!(
        json.encode_utf16().count() * 2 <= 2560,
        "{} bytes",
        json.len() * 2
    );
    let kept: Vec<PairedNumber> = serde_json::from_str(&json).unwrap();
    assert!(kept.len() >= 20, "kept {}", kept.len());
    assert_eq!(kept.last(), numbers.last(), "the newest is kept");
    assert_eq!(&numbers[numbers.len() - kept.len()..], &kept[..]);
}

/// Closing Add device stops T: it answers no message that comes later.
#[tokio::test]
async fn closing_add_device_stops_the_handshake() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_pairings().await;
    let TrustedPairingDto::Showing { code, .. } =
        start_trusted_at(pc::RelayAddress::from_saved(&url).unwrap())
            .await
            .unwrap()
    else {
        panic!("no code")
    };
    // The relay keeps the session open, as a dishonest one could.
    relay.lock().unwrap().keep_open = true;
    cancel_trusted().await;
    let code = pc::PairingCode::parse(&code).unwrap();
    let (m1, _waiting) = pc::NewWaiting::start(code).unwrap();
    relay.lock().unwrap().slots.insert(1, m1);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        !relay.lock().unwrap().slots.contains_key(&2),
        "no M2 after closing"
    );
    clear_session().unwrap();
}

/// A code read through `accept_relay` is remembered as used.
#[tokio::test]
async fn accepting_the_relay_uses_up_the_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    forget_pairings().await;
    clear_session().unwrap();
    let (url, _relay) = serve(relay_with_list());
    let waiting = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    let text = waiting.code().to_text();
    read_code(&text).await.unwrap();
    accept_relay().await.unwrap();
    cancel_new().await;
    assert!(read_code(&text).await.unwrap_err().contains("used already"));
    forget_pairings().await;
}

/// The identity check names one session.
#[tokio::test]
async fn an_identity_check_for_another_session_adds_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, _, _n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    assert!(
        add_device(IdentityChecked::for_test([0; 16], public_key(&N_SEED)))
            .await
            .is_err()
    );
    assert!(relay.lock().unwrap().uploads.is_empty());
    clear_session().unwrap();
}

/// What T builds on, read again right before the upload: its tenant and epoch, T itself with
/// its own key, and no other key for the new device's id.
#[tokio::test]
async fn trusted_checks_the_list_it_builds_on() {
    let _slot = tests::SESSION_SLOT.lock().await;
    type Change = Box<dyn Fn(&mut SignedRoster)>;
    let cases: Vec<(&str, Change)> = vec![
        (
            "another tenant",
            Box::new(|l| l.tenant_id = Uuid::from_u128(78)),
        ),
        ("another epoch", Box::new(|l| l.vault_key_epoch = 1)),
        (
            "T missing",
            Box::new(|l| l.devices.retain(|d| d.client_id != Uuid::from_u128(1))),
        ),
        (
            "N with another key",
            Box::new(|l| l.devices.push(entry(N_ID, &[8; 32]))),
        ),
    ];
    for (name, change) in cases {
        let (url, relay) = serve(relay_with_list());
        trusted_at(&url);
        let (number, session_id, _n) = until_number(&url).await;
        compare_number(&number).await.unwrap();
        let mut moved = first_list();
        moved.counter = 5;
        moved.devices.push(entry(9, &[9; 32]));
        change(&mut moved);
        relay.lock().unwrap().list = Some(signed(&moved));
        let at = add_device(checked(session_id)).await;
        assert!(
            !matches!(at, Ok(TrustedPairingDto::Added { .. })),
            "{name}: {at:?}"
        );
        assert!(relay.lock().unwrap().uploads.is_empty(), "{name}");
        clear_session().unwrap();
    }
}

/// The relay's sign-in answer against the grant, one difference at a time.
#[test]
fn the_sign_in_answer_must_match_the_grant() {
    let n_key = public_key(&N_SEED);
    let mut list = first_list();
    list.devices.push(entry(N_ID, &N_SEED));
    let make = |list: &SignedRoster, tenant: u128, email: &str| {
        let (_, signature, _) = sign_roster_for_upload(list, &KEY).unwrap();
        let sig: [u8; 64] = B64.decode(&signature).unwrap().try_into().unwrap();
        let grant = pc::Grant {
            tenant_id: TENANT.to_be_bytes(),
            email: EMAIL.into(),
            vault_key: Zeroizing::new(KEY),
            vault_key_epoch: 0,
            salt_enc: SALT,
            roster_signature: sig,
        };
        let finished = PairFinished {
            access_token: Zeroizing::new("a".into()),
            refresh_token: Zeroizing::new("r".into()),
            tenant_id: Uuid::from_u128(tenant),
            email: email.into(),
            salt_enc: B64.encode(SALT),
            device_list: serde_json::to_value(list).unwrap(),
            signature,
            wrapped_keyring: None,
        };
        (grant, finished)
    };
    let id = Uuid::from_u128(N_ID);
    let (g, f) = make(&list, TENANT, EMAIL);
    assert!(check_against_grant(&g, &f, id, &n_key).is_ok());
    let (g, f) = make(&list, TENANT, "PAIRING@example.test");
    assert!(
        check_against_grant(&g, &f, id, &n_key).is_ok(),
        "case doesn't count"
    );

    let (g, f) = make(&list, 78, EMAIL);
    assert!(check_against_grant(&g, &f, id, &n_key).is_err(), "tenant");
    let (g, f) = make(&list, TENANT, "other@example.test");
    assert!(check_against_grant(&g, &f, id, &n_key).is_err(), "email");
    let mut other = list.clone();
    other.tenant_id = Uuid::from_u128(78);
    let (g, f) = make(&other, TENANT, EMAIL);
    assert!(
        check_against_grant(&g, &f, id, &n_key).is_err(),
        "list's tenant"
    );
    let mut other = list.clone();
    other.vault_key_epoch = 1;
    let (g, f) = make(&other, TENANT, EMAIL);
    assert!(
        check_against_grant(&g, &f, id, &n_key).is_err(),
        "list's epoch"
    );
    let (g, f) = make(&first_list(), TENANT, EMAIL);
    assert!(
        check_against_grant(&g, &f, id, &n_key).is_err(),
        "N not on it"
    );
    let (g, f) = make(&list, TENANT, EMAIL);
    assert!(
        check_against_grant(&g, &f, id, &[8; 32]).is_err(),
        "N with another key"
    );
}

/// T's access token ran out and nothing renewed it yet: a refused write renews it once and
/// sends the same message again.
#[tokio::test]
async fn a_refused_token_is_renewed_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    relay.lock().unwrap().t_bearer = Some("t-access-2".into());
    compare_number(&number).await.unwrap();
    let at = add_device(checked(session_id)).await.unwrap();
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    assert_eq!(load_session().unwrap().unwrap().bearer, "t-access-2");
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    clear_session().unwrap();
}

/// Leaving once the record is staged is "Not now": M6 still goes, the sign-in stays, and
/// the question is there at the next start.
#[tokio::test]
async fn leaving_after_staging_keeps_the_question() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.hold = Some(("PUT /pair/message?slot=6 ", Duration::from_millis(1500)));
    let (url, relay) = serve(r);
    let number = paired_up_to_the_number(&url).await;
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(relay.lock().unwrap().held, "M6 was sent");
    cancel_new().await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(relay.lock().unwrap().signed_out.is_empty());
    assert_eq!(
        pairing_staged::staged_question().unwrap().unwrap().number,
        number
    );
    wait_trusted(|s| matches!(s, TrustedPairingDto::Added { finished: true, .. })).await;
    cancel_trusted().await;
    forget_pairings().await;
    clear_session().unwrap();
}

/// Leaving while `pair/finish` is on its way: N sends no M6, so T never shows the setup as
/// finished, and the sign-in that comes back is ended.
#[tokio::test]
async fn leaving_during_the_sign_in_sends_no_m6() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.hold = Some(("POST /auth/pair/finish", Duration::from_millis(1500)));
    let (url, relay) = serve(r);
    let number = paired_up_to_the_number(&url).await;
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(relay.lock().unwrap().held, "N asked to sign in");
    cancel_new().await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    {
        let r = relay.lock().unwrap();
        assert!(!r.slots.contains_key(&6), "no M6");
        assert_eq!(r.signed_out, vec!["n-refresh".to_string()], "sign-in ended");
    }
    assert!(matches!(
        trusted_status().await,
        Some(TrustedPairingDto::Added {
            finished: false,
            ..
        })
    ));
    cancel_trusted().await;
    clear_session().unwrap();
}

/// T shows a code at `url`, and N reads it and accepts the relay. Returns the number N
/// shows, with T's session stored again.
async fn paired_up_to_the_number(url: &str) -> String {
    trusted_at(url);
    forget_pairings().await;
    let TrustedPairingDto::Showing { code, .. } =
        start_trusted_at(pc::RelayAddress::from_saved(url).unwrap())
            .await
            .unwrap()
    else {
        panic!("no code")
    };
    let t_session = load_session().unwrap().unwrap();
    clear_session().unwrap();
    read_code(&code).await.unwrap();
    accept_relay().await.unwrap();
    let NewPairingDto::Showing { number, .. } =
        wait_new(|s| matches!(s, NewPairingDto::Showing { .. })).await
    else {
        unreachable!()
    };
    store_session(&t_session).unwrap();
    number
}

/// N stops, then T goes on: N neither signs in nor sends M6.
async fn n_stopped_does_nothing_more(stop: impl std::future::Future<Output = ()>) {
    let (url, relay) = serve(relay_with_list());
    let number = paired_up_to_the_number(&url).await;
    let t_session = load_session().unwrap().unwrap();
    clear_session().unwrap();
    stop.await;
    store_session(&t_session).unwrap();
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    {
        let r = relay.lock().unwrap();
        assert_eq!(r.finishes, 0, "N didn't sign in");
        assert!(!r.slots.contains_key(&6), "no M6");
    }
    forget_pairings().await;
    clear_session().unwrap();
}

async fn asked_to_finish(relay: &Mutex<Relay>, times: usize) {
    for _ in 0..200 {
        if relay.lock().unwrap().finishes >= times {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("N never asked {times} times");
}

/// Too many sign-ins from this network just now: N asks again, as late as the relay says but not
/// sooner than after a second, and the pairing goes on.
#[tokio::test]
async fn a_busy_relay_is_asked_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (retry_after, pauses) in [(None, [2, 4]), (Some(3), [3, 3]), (Some(0), [1, 1])] {
        let (at, relay, n) = added_with(|relay| {
            relay.busy = 2;
            relay.retry_after = retry_after;
        })
        .await;
        assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
        assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
        let done = now();
        let r = relay.lock().unwrap();
        assert_eq!(r.finishes, 3);
        let waited = [r.busy_at[1] - r.busy_at[0], done - r.busy_at[1]];
        for (waited, pause) in waited.into_iter().zip(pauses) {
            let pause = Duration::from_secs(pause);
            assert!(
                waited >= pause && waited < pause + Duration::from_millis(1500),
                "{waited:?} instead of {pause:?}"
            );
        }
    }
    forget_pairings().await;
    clear_session().unwrap();
}

/// The relay stays busy until the pairing's time is over, or longer than it has left.
#[tokio::test]
async fn a_relay_that_stays_busy_ends_the_pairing_on_time() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for retry_after in [None, Some(3600)] {
        let (_, relay, n) = added_with(|relay| {
            relay.busy = usize::MAX;
            relay.retry_after = retry_after;
        })
        .await;
        asked_to_finish(&relay, 1).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!n.is_finished(), "still has time");
        skew_clock(SESSION_LIMIT);
        let ended = tokio::time::timeout(Duration::from_secs(10), n).await;
        skew_clock(Duration::ZERO);
        let ended = ended.expect("N went on after its time was over").unwrap();
        assert_eq!(
            ended.err().unwrap().0,
            "Pairing took too long. Make a new code on your other computer."
        );
        assert_eq!(relay.lock().unwrap().finishes, 1);
        assert!(!relay.lock().unwrap().slots.contains_key(&6), "no M6");
        forget_pairings().await;
    }
    clear_session().unwrap();
}

/// Leaving the pairing screen while N waits for a busy relay: it doesn't ask again.
#[tokio::test]
async fn leaving_while_the_relay_is_busy_stops_it() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        busy: usize::MAX,
        ..relay_with_list()
    });
    let number = paired_up_to_the_number(&url).await;
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    asked_to_finish(&relay, 1).await;
    cancel_new().await;
    tokio::time::sleep(Duration::from_millis(3000)).await;
    assert_eq!(relay.lock().unwrap().finishes, 1);
    cancel_trusted().await;
    clear_session().unwrap();
}

/// N's five minutes end while it shows the number (from the review).
#[tokio::test]
async fn the_new_device_stops_when_its_time_runs_out() {
    let _slot = tests::SESSION_SLOT.lock().await;
    n_stopped_does_nothing_more(async {
        skew_clock(SESSION_LIMIT);
        let shown = new_status().await;
        skew_clock(Duration::ZERO);
        assert!(matches!(shown, Some(NewPairingDto::Stopped { .. })));
    })
    .await;
}

/// Another code read on N ends the first pairing (from the review).
#[tokio::test]
async fn reading_another_code_stops_the_first_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (other_url, _other) = serve(relay_with_list());
    n_stopped_does_nothing_more(async {
        let other =
            pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&other_url).unwrap()).unwrap();
        read_code(&other.code().to_text()).await.unwrap();
    })
    .await;
}

#[path = "sync_pairing_staged_tests.rs"]
mod staged;

#[path = "sync_pairing_check_tests.rs"]
mod check;

/// The JSON the screens read. `rename_all` on an enum renames only its variants, so a field
/// with more than one word that lost its own rename would reach the webview in snake_case.
#[test]
fn the_screens_get_camel_case_fields() {
    use super::pairing::PairingOfferDto;
    use serde_json::{json, to_value};
    assert_eq!(
        to_value(TrustedPairingDto::Showing {
            code: "c".into(),
            relay: "r".into(),
            plain_http: true,
            seconds_left: 3,
        })
        .unwrap(),
        json!({ "phase": "showing", "code": "c", "relay": "r", "plainHttp": true, "secondsLeft": 3 })
    );
    assert_eq!(
        to_value(TrustedPairingDto::Added {
            name: "n".into(),
            number: "1735".into(),
            fingerprint: "F".into(),
            finished: false,
            not_finished: true,
        })
        .unwrap(),
        json!({
            "phase": "added", "name": "n", "number": "1735", "fingerprint": "F",
            "finished": false, "notFinished": true,
        })
    );
    assert_eq!(
        to_value(TrustedPairingDto::OtherAccount).unwrap(),
        json!({ "phase": "otherAccount" })
    );
    assert_eq!(
        to_value(NewPairingDto::Read {
            relay: "r".into(),
            plain_http: true,
        })
        .unwrap(),
        json!({ "phase": "read", "relay": "r", "plainHttp": true })
    );
    assert_eq!(
        to_value(NewPairingDto::KnowsAnotherAccount {
            relay: "r".into(),
            server_url: "https://r".into(),
            email: "e".into(),
        })
        .unwrap(),
        json!({ "phase": "knowsAnotherAccount", "relay": "r", "serverUrl": "https://r", "email": "e" })
    );
    assert_eq!(
        to_value(NewPairingDto::OtherAccount { own_id: true }).unwrap(),
        json!({ "phase": "otherAccount", "ownId": true })
    );
    assert_eq!(
        to_value(NewPairingDto::Joined {
            number: "1735".into(),
            name: "n".into(),
            email: "e".into(),
            relay: "r".into(),
        })
        .unwrap(),
        json!({ "phase": "joined", "number": "1735", "name": "n", "email": "e", "relay": "r" })
    );
    assert_eq!(
        to_value(PairingOfferDto::NotOffered).unwrap(),
        json!("notOffered")
    );
}

#[path = "sync_recovery_code_tests.rs"]
mod recovery_code;

/// T's access token ran out and can't be renewed: a request says why, and doesn't blame the code.
#[tokio::test]
async fn a_request_says_why_the_sign_in_could_not_be_renewed() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (ended, why) in [(true, SIGN_IN_EXPIRED), (false, UNREACHABLE)] {
        let run_out = |relay: &mut Relay| {
            relay.t_bearer = Some("t-access-2".into());
            relay.runs_out_at_upload = true;
            relay.refuse_renewal = ended;
            relay.renewal_unreachable = !ended;
        };
        let (url, relay) = serve(relay_with_list());
        run_out(&mut relay.lock().unwrap());
        trusted_at(&url);
        let mailbox = Mailbox::new(&url, &[8; 16], true).unwrap();
        assert_eq!(mailbox.open().await.unwrap_err().0, why);
        assert_eq!(mailbox.write(2, b"m2").await.unwrap_err().0, why);
        relay.lock().unwrap().open = true;
        let PasswordAnswer::Stop(said) = mailbox.password_wrap("key").await else {
            panic!("no stop");
        };
        assert_eq!(said, why);
        assert_eq!(relay.lock().unwrap().renewals.len(), 3, "once per request");
        assert!(relay.lock().unwrap().slots.is_empty());

        let (at, relay, n) = added_with(run_out).await;
        let TrustedPairingDto::Stopped { reason } = at else {
            panic!("{at:?}");
        };
        assert_eq!(reason, why);
        let relay = relay.lock().unwrap();
        assert!(relay.uploads.is_empty() && !relay.slots.contains_key(&5));
        assert_eq!(relay.renewals.len(), 1);
        n.abort();
    }
    clear_session().unwrap();
}

/// Without a readable sign-in T sends nothing, and says it is the storage.
#[tokio::test]
async fn unreadable_storage_sends_nothing() {
    if !tests::alone("unreadable_storage_sends_nothing") {
        return;
    }
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let session = load_session().unwrap().unwrap();
    let mailbox = Mailbox::new(&url, &[8; 16], true).unwrap();
    reset_cache_for_test();
    REFUSE_READS.store(true, Ordering::SeqCst);
    let opened = mailbox.open().await.unwrap_err().0;
    let wrote = mailbox.write(2, b"m2").await.unwrap_err().0;
    let password = mailbox.password_wrap("key").await;
    let deadline = Instant::now() + Duration::from_secs(5);
    let read = mailbox.read(1, deadline).await.unwrap_err().0;
    let uploaded = put_paired_roster(&session, &serde_json::json!({})).await;
    mailbox.cancel().await;
    assert_eq!(
        [opened.as_str(), &wrote, &read],
        [cache::STORAGE_UNREADABLE; 3]
    );
    assert!(matches!(password, PasswordAnswer::Stop(said) if said == cache::STORAGE_UNREADABLE));
    assert!(
        matches!(uploaded, Err(Upload::Refused(PairStop(said))) if said == cache::STORAGE_UNREADABLE)
    );
    assert_eq!(relay.lock().unwrap().requests, 0);

    // The sign-in is in memory, and the storage can't be read when it has to be renewed.
    REFUSE_READS.store(false, Ordering::SeqCst);
    reset_cache_for_test();
    let (at, relay, n) = added_with(|relay| {
        relay.t_bearer = Some("t-access-2".into());
        relay.runs_out_at_upload = true;
        relay.storage_fails_at_upload = true;
    })
    .await;
    let TrustedPairingDto::Stopped { reason } = at else {
        panic!("{at:?}");
    };
    assert_eq!(reason, cache::STORAGE_UNREADABLE);
    let relay = relay.lock().unwrap();
    assert!(relay.ran_out, "the upload was refused");
    assert!(relay.uploads.is_empty() && relay.renewals.is_empty());
    n.abort();
}

/// T has signed out and in at another relay while it waits: the first one gets nothing.
#[tokio::test]
async fn a_read_after_signing_in_elsewhere_sends_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    let mailbox = Mailbox::new(&url, &[8; 16], true).unwrap();
    let (elsewhere, other) = serve(relay_with_list());
    trusted_at(&elsewhere);
    let deadline = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        mailbox.read(1, deadline).await.unwrap_err().0,
        SIGN_IN_EXPIRED
    );
    assert_eq!(relay.lock().unwrap().requests, 0);
    assert_eq!(other.lock().unwrap().requests, 0);
    clear_session().unwrap();
}

/// What T ends with, and the words if it stopped.
fn stopped(at: TrustedPairingDto) -> String {
    let TrustedPairingDto::Stopped { reason } = at else {
        panic!("{at:?}")
    };
    reason
}

/// T's access token ran out before it reads the list: when Add device opens, when it adds the
/// device, or when it reads the list again for its second upload. It is renewed once.
#[tokio::test]
async fn a_token_that_ran_out_is_renewed_to_read_the_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        ran_out: true,
        t_bearer: Some("t-access-2".into()),
        ..relay_with_list()
    });
    trusted_at(&url);
    let address = pc::RelayAddress::from_saved(&url).unwrap();
    let at = start_trusted_at(address).await.unwrap();
    assert!(matches!(at, TrustedPairingDto::Showing { .. }), "{at:?}");
    assert_eq!(relay.lock().unwrap().renewals, ["t-refresh"]);

    for (answers, reads_before) in [(vec![], 0), (vec![Answer::Changed], 1)] {
        let uploads = answers.len() + 1;
        let (at, relay, n) = added_with(|relay| {
            relay.answers = answers;
            relay.t_bearer = Some("t-access".into());
            let mut reads = 0;
            relay.hook = Some(Box::new(move |relay, request, _| {
                if request.starts_with("GET /devices/roster") {
                    if reads == reads_before {
                        relay.ran_out = true;
                        relay.t_bearer = Some("t-access-2".into());
                    }
                    reads += 1;
                }
                None
            }));
        })
        .await;
        assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
        assert_eq!(relay.lock().unwrap().uploads.len(), uploads);
        assert_eq!(relay.lock().unwrap().renewals, ["t-refresh"]);
        assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    }
    clear_session().unwrap();
}

/// T can't read the list. It says so in the same words as everywhere else in pairing.
#[tokio::test]
async fn a_list_that_cannot_be_read_says_why() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let refused = json(401, serde_json::json!({ "code": "unauthorized" }));
    let broken = json(503, serde_json::json!({ "error": "unavailable" }));
    for (reply, renewals, why) in [
        (None, 0, UNREACHABLE),
        (broken, 0, UNREACHABLE),
        (refused, 1, SIGN_IN_EXPIRED),
    ] {
        let no_list = |relay: &mut Relay| {
            let reply = reply.clone();
            relay.hook = Some(Box::new(move |_, request, _| {
                request
                    .starts_with("GET /devices/roster")
                    .then(|| reply.clone())
            }));
        };
        let (url, relay) = serve(relay_with_list());
        no_list(&mut relay.lock().unwrap());
        trusted_at(&url);
        let address = pc::RelayAddress::from_saved(&url).unwrap();
        assert_eq!(start_trusted_at(address).await.unwrap_err(), why);
        assert_eq!(relay.lock().unwrap().renewals.len(), renewals);

        let (at, relay, n) = added_with(no_list).await;
        assert_eq!(stopped(at), why);
        assert!(relay.lock().unwrap().uploads.is_empty());
        assert_eq!(relay.lock().unwrap().renewals.len(), renewals);
        n.abort();
    }
    clear_session().unwrap();
}

/// Loses the answer to every upload, which the relay stores, and then the next `lost` reads of the
/// list. Counts those reads.
fn drops_out(relay: &mut Relay, mut lost: usize) -> Arc<std::sync::atomic::AtomicUsize> {
    let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = reads.clone();
    relay.answers = vec![Answer::ReplyLost, Answer::ReplyLost];
    relay.hook = Some(Box::new(move |relay, request, _| {
        if relay.uploads.is_empty() || !request.starts_with("GET /devices/roster") {
            return None;
        }
        count.fetch_add(1, Ordering::SeqCst);
        lost = lost.checked_sub(1)?;
        Some(None)
    }));
    reads
}

/// The connection is gone for a few seconds, so the first reads after the upload are lost too.
#[tokio::test]
async fn a_short_dropout_after_the_upload_is_waited_out() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (at, relay, n) = added_with(|relay| {
        drops_out(relay, 2);
    })
    .await;
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    assert_eq!(relay.lock().unwrap().uploads.len(), 1);
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    clear_session().unwrap();
}

/// If the list can't be read after an unclear answer, T neither uploads again nor grants.
#[tokio::test]
async fn an_upload_that_cannot_be_checked_stops_the_add() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut reads = None;
    let (at, relay, n) = added_with(|relay| reads = Some(drops_out(relay, usize::MAX))).await;
    assert_eq!(stopped(at), UNREACHABLE);
    assert_eq!(reads.unwrap().load(Ordering::SeqCst), 4);
    assert_eq!(relay.lock().unwrap().uploads.len(), 1);
    assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
    n.abort();
    clear_session().unwrap();
}

/// The list isn't read again once Add device was closed or the pairing's time is over.
#[tokio::test]
async fn closing_or_the_time_limit_ends_the_wait_for_the_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for close in [true, false] {
        let (url, relay) = serve(relay_with_list());
        trusted_at(&url);
        let (number, session_id, n) = until_number(&url).await;
        compare_number(&number).await.unwrap();
        let reads = drops_out(&mut relay.lock().unwrap(), usize::MAX);
        let add = tokio::spawn(add_device(checked(session_id)));
        for _ in 0..200 {
            if reads.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        if close {
            cancel_trusted().await;
        } else {
            skew_clock(SESSION_LIMIT);
        }
        let at = add.await.unwrap().unwrap();
        skew_clock(Duration::ZERO);
        assert_eq!(stopped(at), UNREACHABLE);
        assert_eq!(reads.load(Ordering::SeqCst), 1, "closed: {close}");
        assert_eq!(relay.lock().unwrap().uploads.len(), 1);
        n.abort();
        forget_pairings().await;
    }
    clear_session().unwrap();
}

/// The upload's answer was lost and the access token ran out before the list is read.
#[tokio::test]
async fn a_token_that_ran_out_is_renewed_to_check_the_upload() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (at, relay, n) = added_with(|relay| {
        relay.answers = vec![Answer::ReplyLost];
        relay.t_bearer = Some("t-access".into());
        relay.hook = Some(Box::new(|relay, request, _| {
            if !relay.uploads.is_empty() && request.starts_with("GET /devices/roster") {
                relay.ran_out = true;
                relay.t_bearer = Some("t-access-2".into());
            }
            None
        }));
    })
    .await;
    assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
    let renewals = relay.lock().unwrap().renewals.clone();
    assert_eq!(renewals, ["t-refresh"]);
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    clear_session().unwrap();
}

/// The connection was gone after the upload, and the access token runs out before the list can be
/// read, at any of the later reads. A relay that refuses the new token too isn't asked for another.
#[tokio::test]
async fn a_token_that_runs_out_while_waiting_for_the_list_is_renewed_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (lost, takes_the_new_one) in [(1, true), (3, true), (1, false)] {
        let mut reads = None;
        let (at, relay, n) = added_with(|relay| {
            let dropped = drops_out(relay, lost);
            let mut drop_out = relay.hook.take().unwrap();
            relay.t_bearer = Some("t-access".into());
            let count = dropped.clone();
            relay.hook = Some(Box::new(move |relay, request, body| {
                let answer = drop_out(relay, request, body);
                if count.load(Ordering::SeqCst) == lost + 1 && !relay.ran_out {
                    relay.ran_out = true;
                    relay.t_bearer = Some("t-access-2".into());
                }
                if relay.ran_out && !takes_the_new_one && request.contains(" /devices/roster") {
                    return Some(json(401, serde_json::json!({ "code": "unauthorized" })));
                }
                answer
            }));
            reads = Some(dropped);
        })
        .await;
        assert_eq!(
            relay.lock().unwrap().renewals,
            ["t-refresh"],
            "after {lost}"
        );
        assert_eq!(relay.lock().unwrap().uploads.len(), 1, "after {lost}");
        if takes_the_new_one {
            assert!(matches!(at, TrustedPairingDto::Added { .. }), "{at:?}");
            assert_eq!(reads.unwrap().load(Ordering::SeqCst), lost + 2);
            assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
        } else {
            assert_eq!(stopped(at), SIGN_IN_EXPIRED);
            n.abort();
        }
        forget_pairings().await;
    }
    clear_session().unwrap();
}

/// The person signs out, or in to another relay or account, while T reads the list again after a
/// pause, and T's old token is refused. T stops, and the new sign-in's token is neither sent nor
/// renewed.
#[tokio::test]
async fn a_sign_in_that_changes_while_waiting_for_the_list_is_left_alone() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for to in ["nothing", "another relay", "another account"] {
        let (elsewhere, other) = serve(relay_with_list());
        let mut reads = None;
        let (at, relay, n) = added_with(|relay| {
            let dropped = drops_out(relay, 1);
            let mut drop_out = relay.hook.take().unwrap();
            let count = dropped.clone();
            relay.hook = Some(Box::new(move |relay, request, body| {
                let answer = drop_out(relay, request, body);
                if relay.ran_out || count.load(Ordering::SeqCst) != 2 {
                    return answer;
                }
                // The first read was lost. This is the one after the first pause, and from now on
                // every token is refused.
                relay.ran_out = true;
                relay.t_bearer = Some("nobody has this".into());
                if to == "nothing" {
                    clear_session().unwrap();
                    return answer;
                }
                let mut s = load_session().unwrap().unwrap();
                s.bearer = "new-access".into();
                s.refresh_token = Some("new-refresh".into());
                if to == "another relay" {
                    s.server_url = elsewhere.clone();
                } else {
                    s.tenant_id = Uuid::from_u128(5);
                }
                store_session(&s).unwrap();
                answer
            }));
            reads = Some(dropped);
        })
        .await;
        assert_eq!(stopped(at), SIGN_IN_EXPIRED, "{to}");
        // The lost one, and the refused one with T's old token.
        assert_eq!(reads.unwrap().load(Ordering::SeqCst), 2, "{to}");
        let relay = relay.lock().unwrap();
        assert_eq!(relay.uploads.len(), 1, "{to}");
        assert!(!relay.slots.contains_key(&5), "{to}: no M5");
        assert!(relay.renewals.is_empty(), "{to}");
        assert!(!relay.bearers.contains("new-access"), "{to}");
        assert_eq!(other.lock().unwrap().requests, 0, "{to}");
        n.abort();
    }
    clear_session().unwrap();
}

/// The relay took the upload, but T can't save the new list, here because the account's key changed
/// on this device meanwhile. Then the other device gets no keys.
#[tokio::test]
async fn an_upload_that_cannot_be_saved_gets_no_grant() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let other_epoch = saved_list::ListRefused::OtherEpoch.sentence();
    for (new_key, why) in [(false, other_epoch), (true, MAKE_A_NEW_CODE)] {
        let (at, relay, n) = added_with(|relay| {
            relay.hook = Some(Box::new(move |_, request, _| {
                if request.starts_with("PUT /devices/roster") {
                    let mut s = load_session().unwrap().unwrap();
                    s.epoch = 1;
                    if new_key {
                        s.vault_key_b64 = B64.encode(NEW_KEY);
                    }
                    store_session(&s).unwrap();
                }
                None
            }));
        })
        .await;
        assert_eq!(stopped(at), why);
        assert_eq!(relay.lock().unwrap().uploads.len(), 1);
        assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
        let s = load_session().unwrap().unwrap();
        assert!(paired_numbers(&s).is_empty(), "nothing is kept of it");
        n.abort();
        clear_session().unwrap();
    }
}

const NEW_KEY: [u8; 32] = [8; 32];

/// Another command on T has just taken the account's new key, under which the relay's list now is.
fn key_changed(relay: &mut Relay, epoch: u32, devices: Vec<RosterDeviceEntry>) {
    let mut list = relay.list.as_ref().unwrap().0.clone();
    (list.vault_key_epoch, list.counter) = (epoch, list.counter + 1);
    list.devices = devices;
    let (_, signature, _) = sign_roster_for_upload(&list, &NEW_KEY).unwrap();
    relay.list = Some((list, signature));
    take_new_key(epoch);
}

fn take_new_key(epoch: u32) {
    let mut s = load_session().unwrap().unwrap();
    (s.vault_key_b64, s.epoch) = (B64.encode(NEW_KEY), epoch);
    store_session(&s).unwrap();
}

/// What `GET /devices/roster` answers now.
fn list_now(relay: &Relay) -> Option<Option<Reply>> {
    let (list, signature) = relay.list.as_ref().unwrap();
    Some(json(
        200,
        serde_json::json!({
            "device_list": list, "signature": signature,
            "counter": list.counter, "vault_key_epoch": list.vault_key_epoch,
        }),
    ))
}

/// Another command on T follows a key change while it adds a device. The pairing stops: it neither
/// goes on under the new key nor hands it out.
#[tokio::test]
async fn a_key_change_ends_the_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let t = || vec![entry(1, &T_SEED)];
    // Before T reads the list. The key alone may be another one.
    for epoch in [0, 1] {
        let (at, relay, n) = added_with(|relay| key_changed(relay, epoch, t())).await;
        assert_eq!(stopped(at), MAKE_A_NEW_CODE, "epoch {epoch}");
        assert!(relay.lock().unwrap().uploads.is_empty());
        n.abort();
    }
    // While T reads the list for its first or second upload.
    for (answers, read) in [(vec![], 1), (vec![Answer::Changed], 2)] {
        let (at, relay, n) = added_with(|relay| {
            relay.answers = answers;
            let mut reads = 0;
            relay.hook = Some(Box::new(move |relay, request, _| {
                if !request.starts_with("GET /devices/roster") {
                    return None;
                }
                reads += 1;
                if reads != read {
                    return None;
                }
                let before = list_now(relay);
                key_changed(relay, 1, vec![entry(1, &T_SEED)]);
                before
            }));
        })
        .await;
        assert_eq!(stopped(at), MAKE_A_NEW_CODE, "read {read}");
        assert_eq!(relay.lock().unwrap().uploads.len(), read - 1);
        assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
        n.abort();
    }
    // While T looks whether an upload without an answer arrived. It doesn't look again, also when it
    // had just renewed its token.
    for (change_at, refused) in [(1, None), (2, None), (3, Some(2))] {
        let reads = Arc::new(Mutex::new(0));
        let counted = reads.clone();
        let (at, relay, n) = added_with(|relay| {
            relay.answers = vec![Answer::ReplyLost];
            relay.hook = Some(Box::new(move |relay, request, _| {
                if relay.uploads.is_empty() || !request.starts_with("GET /devices/roster") {
                    return None;
                }
                let mut reads = counted.lock().unwrap();
                *reads += 1;
                if *reads == change_at {
                    take_new_key(1);
                }
                let status = if Some(*reads) == refused { 401 } else { 503 };
                Some(json(status, serde_json::json!({})))
            }));
        })
        .await;
        assert_eq!(stopped(at), MAKE_A_NEW_CODE, "check {change_at}");
        assert_eq!(*reads.lock().unwrap(), change_at);
        assert!(!relay.lock().unwrap().slots.contains_key(&5), "no M5");
        n.abort();
    }
    clear_session().unwrap();
}

/// Another device removed N, which changed the key, and T followed. The pairing that was open
/// doesn't put N back on the list.
#[tokio::test]
async fn a_pairing_from_before_a_removal_adds_nobody_back() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut both = first_list();
    both.counter += 1;
    both.devices.push(entry(N_ID, &N_SEED));
    let (url, relay) = serve(Relay {
        list: Some(signed(&both)),
        ..Default::default()
    });
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    key_changed(&mut relay.lock().unwrap(), 1, vec![entry(1, &T_SEED)]);
    let at = add_device(checked(session_id)).await.unwrap();
    assert_eq!(stopped(at), MAKE_A_NEW_CODE);
    {
        let relay = relay.lock().unwrap();
        assert!(relay.uploads.is_empty());
        assert!(!relay.slots.contains_key(&5), "no M5");
    }
    n.abort();
    clear_session().unwrap();
}

/// The key changes once the new list is saved, right before the grant is made.
#[tokio::test]
async fn a_key_change_right_before_the_grant_stops_it() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (at, relay, n) = added_with(|relay| {
        relay.hook = Some(Box::new(|_, request, _| {
            if request.starts_with("PUT /devices/roster") {
                let (holds, held) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _held = hold_trusted();
                    holds.send(()).unwrap();
                    let before = first_list().counter as i64;
                    for _ in 0..1000 {
                        if load_session().unwrap().unwrap().roster_counter != before {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    // T's own check after saving the list comes first.
                    std::thread::sleep(Duration::from_millis(200));
                    take_new_key(1);
                });
                held.recv().unwrap();
            }
            None
        }));
    })
    .await;
    assert_eq!(stopped(at), MAKE_A_NEW_CODE);
    let relay = relay.lock().unwrap();
    assert_eq!(relay.uploads.len(), 1);
    assert!(!relay.slots.contains_key(&5), "no M5");
    drop(relay);
    n.abort();
    clear_session().unwrap();
}

/// T makes the codes, so only N sends the person to the other computer for one.
#[tokio::test]
async fn only_the_new_device_asks_for_a_code_from_the_other_computer() {
    const THERE: &str = "on your other computer";
    let _slot = tests::SESSION_SLOT.lock().await;
    // The relay's session is over: neither side can read or write, and T can't check a password.
    let (url, _relay) = serve(Relay {
        hook: Some(Box::new(|_, request, _| {
            request
                .contains(" /pair/")
                .then(|| json(404, serde_json::json!({})))
        })),
        ..relay_with_list()
    });
    trusted_at(&url);
    for (opener, asks) in [(true, false), (false, true)] {
        let mailbox = Mailbox::new(&url, &[8; 16], opener).unwrap();
        for deadline in [now(), now() + Duration::from_secs(60)] {
            let PairStop(why) = mailbox.read(1, deadline).await.unwrap_err();
            assert_eq!(why.contains(THERE), asks, "opener {opener}: {why}");
        }
        let PairStop(why) = mailbox.write(1, b"m").await.unwrap_err();
        assert_eq!(why.contains(THERE), asks, "opener {opener}: {why}");
        if let (true, PasswordAnswer::Stop(why)) = (opener, mailbox.password_wrap("k").await) {
            assert_eq!(why, MAKE_A_NEW_CODE);
        }
    }
    // Everything else a side says is in its own source: T's never sends the person elsewhere, and
    // N's names none of T's sentences and turns every pairing error into its own.
    for source in [
        include_str!("sync_pairing.rs"),
        include_str!("sync_pairing_check.rs"),
    ] {
        assert!(!source.contains(THERE));
    }
    let count = |source: &str, name: &str| {
        let lines = source.lines().filter(|l| !l.trim_start().starts_with("//"));
        lines.filter(|l| l.contains(name)).count()
    };
    let shared = include_str!("../../../../crates/yapstack-sync-client/src/pairing.rs");
    // Where it is written, and where the mailbox picks it.
    for name in ["NEW_CODE_THERE", "TIMED_OUT_THERE"] {
        assert_eq!(count(shared, name), 2, "{name}");
    }
    let n = include_str!("../../../../crates/yapstack-sync-client/src/pairing_new.rs");
    assert_eq!(count(n, "MAKE_A_NEW_CODE"), 0);
    assert_eq!(count(n, "TIMED_OUT"), count(n, "TIMED_OUT_THERE"));
    // Its own line, and the five errors of the pairing itself.
    assert_eq!(count(n, "stopped_on_n"), 6);
    clear_session().unwrap();
}

/// What T sends can't be read: N stops in its own words, at each of the messages.
#[tokio::test]
async fn the_new_device_says_where_to_make_a_new_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for slot in [2, 4, 5] {
        let (url, _relay) = serve(Relay {
            oversized: Some((slot, 8)),
            ..relay_with_list()
        });
        trusted_at(&url);
        let n = if slot == 5 {
            let (number, session_id, n) = until_number(&url).await;
            compare_number(&number).await.unwrap();
            let _ = add_device(checked(session_id)).await;
            n
        } else {
            start_both(&url).await.1
        };
        let Err(PairStop(why)) = n.await.unwrap() else {
            panic!("it read message {slot}");
        };
        assert_eq!(
            why, "Pairing stopped. Make a new code on your other computer.",
            "message {slot}"
        );
        forget_pairings().await;
        clear_session().unwrap();
    }
}
