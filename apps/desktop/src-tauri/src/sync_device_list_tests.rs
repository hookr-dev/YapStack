//! The device list this install saved, against a relay that answers whatever a test tells it
//! to. Everything here goes through the commands the app calls.

use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use yapstack_crypto::rotation::{seal_vault_key, Keyring, VaultWrap};

const KEY: [u8; 32] = [9; 32];
const EMAIL: &str = "device-list@example.test";
const PASSWORD: &str = "correct horse";
const SALT: [u8; 16] = [3; 16];
const RECOVERY: [u8; 20] = [6; 20];

type Hook = Box<dyn FnMut() + Send>;

#[derive(Default)]
struct Relay {
    list: Option<SignedRoster>,
    devices: Vec<(u128, &'static str)>,
    /// This install's own id, listed as waiting to be let in.
    waiting: Option<Uuid>,
    /// Answers to uploads, oldest first. Nothing left means every upload is accepted.
    uploads: Vec<Upload>,
    uploaded: Vec<u64>,
    /// `GET /devices/roster` serves this signature, whatever the list is.
    served_signature: Option<String>,
    /// Runs once, while a list, an upload or a sign-in is being answered.
    meanwhile: Option<Hook>,
    /// The salt and tenant the account has, if not `SALT` and 77.
    salt: Option<[u8; 16]>,
    tenant: Option<u128>,
    /// The vault key the account has, if not `KEY`.
    vault_key: Option<[u8; 32]>,
    /// The answer to `GET /account/keys`. With one, a list under another key is refused.
    keys: Option<serde_json::Value>,
    /// `GET /sync/info` lists `decline: 1`.
    declines: bool,
    /// Devices whose request was declined, by id. Listed as `revoked` with `declined: true`.
    declined: Vec<u128>,
    /// The `code` of a 409 to answer `POST /devices/decline` with, if any.
    decline_refused: Option<&'static str>,
    /// What `POST /devices/decline` was sent: client id and request id.
    decline_calls: Vec<(Uuid, Uuid)>,
    /// `POST /devices/decline` takes only this access token, if any is set.
    decline_bearer: Option<&'static str>,
    /// Refresh tokens `POST /auth/sign-out` was sent.
    signed_out: Vec<String>,
    /// `POST /auth/refresh` is refused with this code.
    refresh_refused: Option<&'static str>,
    /// Answers to `POST /auth/refresh`, oldest first: access and refresh token, or `None` for a
    /// reply that never arrives. Nothing left means `a2` and `r2`.
    renewals: Vec<Option<(String, &'static str)>>,
    /// Refresh tokens `POST /auth/refresh` was sent.
    renewed_with: Vec<String>,
    /// The `date` header of every answer, if any.
    date: Option<String>,
    /// How many reads of the list go unanswered, once `reads_answered` were answered.
    reads_lost: usize,
    reads_answered: usize,
    /// `GET /devices` is refused with a 401, as for an access token that ran out.
    devices_expired: bool,
    /// The password that counts, as its `auth_key`, and the vault key wrapped with it.
    password: Option<(String, String)>,
    /// A recovery sign-in's one change without the current password.
    waiver: bool,
    /// What becomes of the next `PUT /auth/password`, oldest first. Nothing left means normal.
    changes: Vec<Change>,
    /// What becomes of the next `POST /auth/password/check`: this status, or no reply. Nothing left
    /// means normal.
    checks: Vec<Option<&'static str>>,
    checked: usize,
    /// Every `PUT /auth/password`: access token, current and new `auth_key`, wrapped key.
    changed_with: Vec<(String, Option<String>, String, String)>,
    /// How many renewals there were when the access tokens stopped counting. A change made with
    /// one of those is refused.
    tokens_before: usize,
    /// A change still on its way. It arrives after the next one was answered.
    late: Option<serde_json::Value>,
}

#[derive(Clone, Copy, Debug)]
enum Change {
    /// Handled, but the reply never arrives.
    ReplyLost,
    /// Handled, but a proxy in front of the relay lost the reply.
    ReplyLostBehindProxy,
    /// Handled, but the relay goes silent without closing the connection.
    Silent,
    /// Never arrives.
    NeverArrives,
    /// No reply, and it arrives after the next change was answered.
    Late,
    /// Handled, the reply is lost, and then another device sets this password.
    ThenAnother(&'static str),
    /// Never arrives, and another device sets this password.
    LostToAnother(&'static str),
    /// Refused with this status, and nothing is stored.
    Refused(&'static str),
    /// This happens, and only then the request arrives, with an access token that counts no more.
    After(Meanwhile),
    /// Handled, the reply is lost, and then this happens.
    ReplyLostThen(Meanwhile),
}

/// What can end an access token while a password change waits for a reply.
#[derive(Clone, Copy, Debug)]
enum Meanwhile {
    /// The computer sleeps for an hour.
    Sleeps,
    /// The computer sleeps, and wakes without a connection: renewing gets no reply.
    SleepsOffline,
    /// The sign-in is ended by another device.
    Ended,
    /// The person signs out here.
    SignedOut,
    /// The person signs in to another account here.
    OtherAccount,
}

/// Instead of a status: the connection stays open without an answer.
const SILENT: &str = "silent";

/// An `auth_key` and a master key.
type Keys = (String, [u8; 32]);

/// The keys of a password. Each is worked out once, which takes a while.
fn keys_of(password: &str) -> Keys {
    static KNOWN: Mutex<Vec<(String, Keys)>> = Mutex::new(Vec::new());
    let mut known = KNOWN.lock().unwrap();
    if let Some((_, keys)) = known.iter().find(|(p, _)| p == password) {
        return keys.clone();
    }
    let stretch = yapstack_crypto::kdf::client_stretch(password.as_bytes(), &SALT).unwrap();
    let (auth, master) = yapstack_crypto::kdf::split_keys(&stretch);
    let keys = (B64.encode(auth), master.as_slice().try_into().unwrap());
    known.push((password.to_string(), keys.clone()));
    keys
}

/// A password's `auth_key`, and `KEY` wrapped with it.
fn password(password: &str) -> (String, String) {
    let (auth, master) = keys_of(password);
    let wrap = wrap_vault_key(&master, &KEY, WRAP_VAULT_PW_DOMAIN).unwrap();
    (auth, B64.encode(wrap))
}

/// The request id the fake relay gives device `id`.
fn request_of(id: u128) -> Uuid {
    Uuid::from_u128(1000 + id)
}

enum Upload {
    /// Stored, but the reply never arrives.
    ReplyLost,
    /// Stored, but a proxy in front of the relay lost the reply and answers with this status.
    ReplyLostBehindProxy(&'static str),
    /// Stored, but the relay goes silent without closing the connection.
    Silent,
    /// Stored, and no reply arrives. The list is then served with another signature.
    ServedWithAnotherSignature,
    /// No reply arrives, and a changed list is then served with the uploaded signature.
    ServedChanged,
    /// Never arrives, so nothing is stored.
    NeverArrives,
    /// Overtaken by the same upload sent before it: stored by then, so its answer is a conflict.
    Overtaken,
    /// Another device's list is stored instead, and no reply arrives.
    LostToAnother(SignedRoster),
    /// Another device's list was stored first.
    Conflict(SignedRoster),
    /// Refused with this code, and nothing is stored.
    Refused(&'static str),
}

fn device(id: u128) -> RosterDeviceEntry {
    RosterDeviceEntry {
        client_id: Uuid::from_u128(id),
        ed25519_pub: B64.encode([id as u8; 32]),
        label: format!("Device {id}"),
        added_at: "2026-01-01T00:00:00Z".into(),
    }
}

fn list(counter: u64, members: &[u128]) -> SignedRoster {
    SignedRoster {
        version: 1,
        tenant_id: Uuid::from_u128(77),
        vault_key_epoch: 0,
        counter,
        devices: members.iter().copied().map(device).collect(),
    }
}

fn fingerprint_of(roster: &SignedRoster) -> String {
    sign_roster_for_upload(roster, &KEY).unwrap().2
}

fn device_fingerprint(id: u128) -> String {
    sha256_fingerprint(&[id as u8; 32])
}

impl Relay {
    fn tenant(&self) -> Uuid {
        Uuid::from_u128(self.tenant.unwrap_or(77))
    }

    /// The account's key wrapped for the epoch of `list`.
    fn sealed(&self, kind: VaultWrap, root: &[u8; 32], list: &SignedRoster) -> String {
        let (key, epoch) = (self.vault_key.unwrap_or(KEY), list.vault_key_epoch);
        B64.encode(seal_vault_key(kind, root, &key, self.tenant().as_bytes(), epoch).unwrap())
    }

    /// The account's earlier keys, which no device here has.
    fn keyring(&self, list: &SignedRoster) -> Option<String> {
        let (key, epoch) = (self.vault_key.unwrap_or(KEY), list.vault_key_epoch);
        let mut earlier = Keyring::new();
        (0..epoch).for_each(|e| earlier.add(e, &[90 + e as u8; 32]));
        (epoch > 0)
            .then(|| earlier.seal(&key, self.tenant().as_bytes(), epoch).unwrap())
            .map(|sealed| B64.encode(sealed))
    }

    /// Handles one password change as the relay does: status.
    fn change(&mut self, sent: &serde_json::Value) -> &'static str {
        let counts = &self.password.as_ref().unwrap().0;
        let allowed = match sent["current_auth_key"].as_str() {
            Some(current) => current == counts,
            None => std::mem::take(&mut self.waiver),
        };
        if !allowed {
            return "401 Unauthorized";
        }
        let text = |k: &str| sent[k].as_str().unwrap().to_string();
        self.password = Some((text("auth_key"), text("wrapped_vault_key_password")));
        self.waiver = false;
        "200 OK"
    }

    /// The access tokens given out so far count no more.
    fn happens(&mut self, what: Meanwhile) {
        self.tokens_before = self.renewed_with.len();
        match what {
            Meanwhile::Sleeps | Meanwhile::SleepsOffline => {
                TEST_CLOCK_AHEAD.fetch_add(3600, Ordering::SeqCst);
                if matches!(what, Meanwhile::SleepsOffline) {
                    self.renewals.insert(0, None);
                }
            }
            Meanwhile::Ended => self.refresh_refused = Some("unauthorized"),
            Meanwhile::SignedOut => clear_session().unwrap(),
            Meanwhile::OtherAccount => {
                let mut s = load_session().unwrap().unwrap();
                s.tenant_id = Uuid::from_u128(78);
                store_session(&s).unwrap();
            }
        }
    }

    fn answer_change(
        &mut self,
        bearer: &str,
        sent: serde_json::Value,
    ) -> Option<(&'static str, serde_json::Value)> {
        let text = |k: &str| sent[k].as_str().map(str::to_string);
        self.changed_with.push((
            bearer.to_string(),
            text("current_auth_key"),
            text("auth_key").unwrap(),
            text("wrapped_vault_key_password").unwrap(),
        ));
        // An access token that ran out or whose sign-in ended.
        if self.renewed_with.len() == self.tokens_before {
            return Some(("401 Unauthorized", serde_json::json!({})));
        }
        let late = self.late.take();
        let next = (!self.changes.is_empty()).then(|| self.changes.remove(0));
        let empty = serde_json::json!({});
        let reply = match next {
            None => Some((self.change(&sent), empty)),
            Some(Change::ReplyLost) => {
                self.change(&sent);
                None
            }
            Some(Change::ReplyLostBehindProxy) => {
                self.change(&sent);
                Some(("524 Timeout", empty))
            }
            Some(Change::Silent) => {
                self.change(&sent);
                Some((SILENT, empty))
            }
            Some(Change::NeverArrives) => None,
            Some(Change::Late) => {
                self.late = Some(sent);
                None
            }
            Some(Change::ThenAnother(other)) => {
                self.change(&sent);
                self.password = Some(password(other));
                None
            }
            Some(Change::LostToAnother(other)) => {
                self.password = Some(password(other));
                None
            }
            Some(Change::Refused(status)) => Some((status, empty)),
            Some(Change::After(what)) => {
                self.happens(what);
                Some(("401 Unauthorized", empty))
            }
            Some(Change::ReplyLostThen(what)) => {
                self.change(&sent);
                self.happens(what);
                None
            }
        };
        if let Some(late) = late {
            self.change(&late);
        }
        reply
    }

    fn answer(
        &mut self,
        request: &str,
        bearer: &str,
        body: &str,
    ) -> Option<(&'static str, serde_json::Value)> {
        let vault_key = self.vault_key.unwrap_or(KEY);
        let signed = |roster: &SignedRoster| {
            let (device_list, signature, _) = sign_roster_for_upload(roster, &vault_key).unwrap();
            serde_json::json!({
                "device_list": device_list, "signature": signature,
                "counter": roster.counter, "vault_key_epoch": roster.vault_key_epoch,
            })
        };
        let ok = |json| Some(("200 OK", json));
        let salt = self.salt.unwrap_or(SALT);
        let runs_hook = !request.contains(" /devices ")
            && !request.contains("/login/begin")
            && !request.contains("/sync/info");
        // The answer is fixed first, so the hook is what happens while it travels.
        let reply = if request.starts_with("GET /devices/roster")
            && self.reads_answered == 0
            && self.reads_lost > 0
        {
            self.reads_lost -= 1;
            None
        } else if request.starts_with("GET /devices/roster") {
            self.reads_answered = self.reads_answered.saturating_sub(1);
            let mut list = signed(self.list.as_ref().unwrap());
            if let Some(signature) = &self.served_signature {
                list["signature"] = signature.clone().into();
            }
            ok(list)
        } else if request.starts_with("PUT /devices/roster") {
            let sent: serde_json::Value = serde_json::from_str(body).unwrap();
            let stored: SignedRoster = serde_json::from_value(sent["device_list"].clone()).unwrap();
            if self.keys.is_some() && sent["signature"] != signed(&stored)["signature"] {
                return Some((
                    "409 Conflict",
                    serde_json::json!({ "code": "key_epoch_stale" }),
                ));
            }
            self.uploaded.push(stored.counter);
            let accepted = ok(serde_json::json!({
                "counter": stored.counter, "vault_key_epoch": 0,
            }));
            let next = (!self.uploads.is_empty()).then(|| self.uploads.remove(0));
            match next {
                None => {
                    self.list = Some(stored);
                    accepted
                }
                Some(Upload::ReplyLost) => {
                    self.list = Some(stored);
                    None
                }
                Some(Upload::ReplyLostBehindProxy(status)) => {
                    self.list = Some(stored);
                    Some((status, serde_json::json!({})))
                }
                Some(Upload::Silent) => {
                    self.list = Some(stored);
                    Some((SILENT, serde_json::json!({})))
                }
                Some(Upload::ServedWithAnotherSignature) => {
                    self.list = Some(stored);
                    self.served_signature = Some(B64.encode([7u8; 64]));
                    None
                }
                Some(Upload::ServedChanged) => {
                    let mut changed = stored;
                    changed.devices[0].label = "Changed".into();
                    self.list = Some(changed);
                    self.served_signature = Some(sent["signature"].as_str().unwrap().into());
                    None
                }
                Some(Upload::NeverArrives) => None,
                Some(Upload::Overtaken) => {
                    self.list = Some(stored);
                    Some(("409 Conflict", serde_json::json!({})))
                }
                Some(Upload::LostToAnother(other)) => {
                    self.list = Some(other);
                    None
                }
                Some(Upload::Conflict(other)) => {
                    self.list = Some(other);
                    Some(("409 Conflict", serde_json::json!({})))
                }
                Some(Upload::Refused(code)) => {
                    Some(("409 Conflict", serde_json::json!({ "code": code })))
                }
            }
        } else if request.starts_with("GET /devices") && self.devices_expired {
            Some((
                "401 Unauthorized",
                serde_json::json!({ "code": "unauthorized" }),
            ))
        } else if request.starts_with("GET /devices") {
            let devices: Vec<_> = self
                .devices
                .iter()
                .map(|(id, status)| {
                    let mut d = device(*id);
                    let listed = self.list.iter().flat_map(|l| &l.devices);
                    let mut listed = listed.filter(|l| l.client_id == d.client_id);
                    if let Some(known) = listed.next().filter(|_| self.keys.is_some()) {
                        d.ed25519_pub.clone_from(&known.ed25519_pub);
                    }
                    let declined = self.declined.contains(id);
                    serde_json::json!({
                        "client_id": d.client_id, "ed25519_pub": d.ed25519_pub,
                        "label": d.label, "added_at": d.added_at,
                        "status": if declined { "revoked" } else { status },
                        "declined": declined, "request_id": request_of(*id),
                    })
                })
                .chain(self.waiting.map(|id| {
                    let d = device(4);
                    serde_json::json!({
                        "client_id": id, "ed25519_pub": d.ed25519_pub,
                        "label": d.label, "added_at": d.added_at,
                        "status": "pending", "declined": false, "request_id": request_of(4),
                    })
                }))
                .collect();
            ok(serde_json::json!({ "devices": devices }))
        } else if request.starts_with("GET /account/keys") && self.keys.is_some() {
            ok(self.keys.clone().unwrap())
        } else if request.starts_with("POST /auth/password/check") {
            let sent: serde_json::Value = serde_json::from_str(body).unwrap();
            let (auth_key, wrap) = self.password.as_ref().unwrap();
            self.checked += 1;
            if !self.checks.is_empty() {
                let reply = self.checks.remove(0)?;
                return Some((reply, serde_json::json!({})));
            }
            if sent["auth_key"] == auth_key.as_str() {
                ok(serde_json::json!({ "wrapped_vault_key_password": wrap }))
            } else {
                Some((
                    "403 Forbidden",
                    serde_json::json!({ "code": "wrong_password" }),
                ))
            }
        } else if request.starts_with("PUT /auth/password") {
            self.answer_change(bearer, serde_json::from_str(body).unwrap())
        } else if request.starts_with("GET /sync/info") {
            let mut info = serde_json::json!({
                "protocol_version": 1, "min_client_version": "0.0.0", "engine_version": "x",
            });
            if self.declines {
                info["decline"] = 1.into();
            }
            ok(info)
        } else if request.starts_with("POST /devices/decline") {
            let sent: serde_json::Value = serde_json::from_str(body).unwrap();
            let id = |k: &str| Uuid::parse_str(sent[k].as_str().unwrap()).unwrap();
            self.decline_calls.push((id("client_id"), id("request_id")));
            if self.decline_bearer.is_some_and(|want| want != bearer) {
                return Some((
                    "401 Unauthorized",
                    serde_json::json!({ "code": "unauthorized" }),
                ));
            }
            match self.decline_refused {
                Some(code) => Some(("409 Conflict", serde_json::json!({ "code": code }))),
                None => {
                    let declined = id("client_id").as_u128();
                    self.declined.push(declined);
                    ok(serde_json::json!({}))
                }
            }
        } else if request.starts_with("POST /auth/sign-out") {
            let sent: serde_json::Value = serde_json::from_str(body).unwrap();
            self.signed_out
                .push(sent["refresh_token"].as_str().unwrap().to_string());
            ok(serde_json::json!({}))
        } else if request.starts_with("POST /auth/refresh") {
            let sent: serde_json::Value = serde_json::from_str(body).unwrap();
            self.renewed_with
                .push(sent["refresh_token"].as_str().unwrap().to_string());
            let next = (!self.renewals.is_empty()).then(|| self.renewals.remove(0));
            match self.refresh_refused {
                None if next.is_some() => next.unwrap().and_then(|(access, refresh)| {
                    ok(serde_json::json!({
                        "access_token": access, "refresh_token": refresh,
                        "tenant_id": Uuid::from_u128(77),
                    }))
                }),
                Some(code) => Some(("401 Unauthorized", serde_json::json!({ "code": code }))),
                None => ok(serde_json::json!({
                    "access_token": "a2", "refresh_token": "r2",
                    "tenant_id": Uuid::from_u128(77),
                })),
            }
        } else if request.starts_with("POST /auth/login/begin") {
            ok(serde_json::json!({
                "salt_enc": B64.encode(salt), "nonce": B64.encode([1u8; 32]),
            }))
        } else if request.starts_with("POST /auth/recover") {
            let (recovery_key, _) = recovery_key_and_auth(&RECOVERY);
            let list = self.list.as_ref().unwrap();
            let wrap = self.sealed(VaultWrap::Recovery, &recovery_key, list);
            let mut json = signed(list);
            let more = serde_json::json!({
                "access_token": "a", "refresh_token": "r",
                "tenant_id": Uuid::from_u128(self.tenant.unwrap_or(77)),
                "wrapped_vault_key_recovery": wrap, "wrapped_keyring": self.keyring(list), "salt_enc": B64.encode(salt),
            });
            json.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            ok(json)
        } else if request.starts_with("POST /auth/login/finish") {
            let stretch = yapstack_crypto::kdf::client_stretch(PASSWORD.as_bytes(), &salt).unwrap();
            let (_, master) = yapstack_crypto::kdf::split_keys(&stretch);
            let master: [u8; 32] = master.as_slice().try_into().unwrap();
            let list = self.list.as_ref().unwrap();
            let wrap = self.sealed(VaultWrap::Password, &master, list);
            let mut json = signed(list);
            let more = serde_json::json!({
                "access_token": "a", "refresh_token": "r",
                "tenant_id": Uuid::from_u128(self.tenant.unwrap_or(77)),
                "wrapped_vault_key_password": wrap, "wrapped_keyring": self.keyring(list), "salt_enc": B64.encode(salt),
            });
            json.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            ok(json)
        } else {
            Some(("404 Not Found", serde_json::json!({})))
        };
        if runs_hook {
            if let Some(mut hook) = self.meanwhile.take() {
                hook();
            }
        }
        reply
    }
}

fn serve(relay: Relay) -> (String, Arc<Mutex<Relay>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let relay = Arc::new(Mutex::new(relay));
    let shared = relay.clone();
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let mut sock = BufReader::new(sock.unwrap());
            let (mut request, mut bearer, mut length) = (String::new(), String::new(), 0);
            sock.read_line(&mut request).unwrap();
            loop {
                let mut line = String::new();
                if sock.read_line(&mut line).unwrap() <= 2 {
                    break;
                }
                if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if let Some((_, token)) = line.split_once("Bearer ") {
                    bearer = token.trim().to_string();
                }
            }
            let mut body = vec![0; length];
            sock.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let mut relay = shared.lock().unwrap();
            let Some((status, json)) = relay.answer(&request, &bearer, &body) else {
                continue;
            };
            if status == SILENT {
                std::mem::forget(sock);
                continue;
            }
            let date = relay.date.as_ref().map(|d| format!("date: {d}\r\n"));
            let date = date.unwrap_or_default();
            drop(relay);
            let json = json.to_string();
            let _ = write!(
                sock.get_mut(),
                "HTTP/1.1 {status}\r\n{date}content-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n{json}",
                json.len()
            );
        }
    });
    (url, relay)
}

/// Signed in on device 1, with `saved` as the last list it checked.
fn signed_in(url: &str, saved: &SignedRoster) {
    let session = session(url, EMAIL, saved);
    store_session(&session).unwrap();
    saved_list::store_anchor(&session, Some(saved)).unwrap();
}

fn session(url: &str, email: &str, saved: &SignedRoster) -> Session {
    Session {
        server_url: url.into(),
        email: email.into(),
        vault_key_b64: B64.encode(KEY),
        epoch: 0,
        tenant_id: Uuid::from_u128(77),
        bearer: "b".into(),
        refresh_token: None,
        device_fingerprint: None,
        sync_enabled: false,
        client_id: Uuid::from_u128(1),
        device_sk_b64: B64.encode([1u8; 32]),
        salt_enc_b64: Some(B64.encode(SALT)),
        roster_counter: saved.counter as i64,
        roster_fingerprint: Some(fingerprint_of(saved)),
        keyring_b64: None,
    }
}

/// What the session and the account's anchor say, in that order.
fn saved(url: &str) -> [(i64, Option<String>); 2] {
    let s = load_session_from_store().unwrap().unwrap();
    let a = load_account_anchor(url, EMAIL).unwrap().unwrap();
    [
        (s.roster_counter, s.roster_fingerprint),
        (a.roster_counter, a.roster_fingerprint),
    ]
}

fn both(roster: &SignedRoster) -> [(i64, Option<String>); 2] {
    let one = (roster.counter as i64, Some(fingerprint_of(roster)));
    [one.clone(), one]
}

/// Another command in this app saves `roster` while a reply is on its way.
fn another_command_saves(roster: SignedRoster) -> Option<Hook> {
    Some(Box::new(move || {
        let (c, fp) = (roster.counter as i64, fingerprint_of(&roster));
        let s = update_session(|s| {
            s.roster_counter = c;
            s.roster_fingerprint = Some(fp);
            s.bearer = "renewed meanwhile".into();
        })
        .unwrap();
        yapstack_sync_client::saved_list::store_anchor(&DesktopStore, &s, Some(&roster)).unwrap();
    }))
}

async fn sign_in(url: &str) -> Result<SyncStatusDto, String> {
    sign_in_as(url, EMAIL).await
}

async fn sign_in_as(url: &str, email: &str) -> Result<SyncStatusDto, String> {
    assert!(
        !sync_login_begin(url.into(), email.into())
            .await?
            .salt_mismatch
    );
    sync_login_finish(PASSWORD.into()).await
}

fn served(relay: &Arc<Mutex<Relay>>) -> SignedRoster {
    relay.lock().unwrap().list.clone().unwrap()
}

/// The name earlier versions gave an anchor: the address almost as typed and the email in ASCII
/// lower case.
fn earlier_name(server_url: &str, email: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(base_url(server_url).as_bytes());
    h.update([0u8]);
    h.update(email.to_ascii_lowercase().as_bytes());
    let digest: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("{KEYCHAIN_ACCOUNT_ANCHOR_PREFIX}{digest}")
}

fn anchor(tenant: u128, salt: [u8; 16], saved: &SignedRoster) -> AccountAnchor {
    AccountAnchor {
        tenant_id: Uuid::from_u128(tenant),
        epoch: 0,
        salt_enc_b64: Some(B64.encode(salt)),
        roster_counter: saved.counter as i64,
        roster_fingerprint: Some(fingerprint_of(saved)),
        list_key: None,
        members: None,
        removed: Vec::new(),
        forgotten: false,
    }
}

fn store_under(name: &str, a: &AccountAnchor) {
    store_set(name, &serde_json::to_string(a).unwrap()).unwrap();
}

/// Another valid list at the counter this device saved is refused by every command that reads
/// one, and what was saved stays.
#[tokio::test]
async fn another_list_at_the_saved_counter_is_refused() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    let mut faults = Vec::new();
    for command in ["approve", "remove", "sign in"] {
        let (url, relay) = serve(Relay {
            list: Some(list(7, &[1, 2, 4])),
            devices: vec![(3, "pending")],
            ..Default::default()
        });
        signed_in(&url, &known);
        let result = match command {
            "approve" => sync_approve_device(device_fingerprint(3)).await,
            "remove" => sync_remove_device(device_fingerprint(2), PASSWORD.into()).await,
            _ => sign_in(&url).await,
        };
        let uploaded = !relay.lock().unwrap().uploaded.is_empty();
        if result.is_ok() || uploaded || saved(&url) != both(&known) {
            faults.push(command);
        }
    }
    clear_session().unwrap();
    assert!(faults.is_empty(), "went ahead: {faults:?}");
}

/// What is saved never goes back, whichever command finishes last.
#[tokio::test]
async fn a_slower_command_does_not_put_an_older_list_back() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let newer = list(9, &[1, 2, 5]);
    let mut faults = Vec::new();
    for command in ["approve", "remove", "sign in"] {
        let (url, relay) = serve(Relay {
            list: Some(list(6, &[1, 2])),
            devices: vec![(3, "pending")],
            ..Default::default()
        });
        signed_in(&url, &list(5, &[1, 2]));
        relay.lock().unwrap().meanwhile = another_command_saves(newer.clone());
        let _ = match command {
            "approve" => sync_approve_device(device_fingerprint(3)).await,
            "remove" => sync_remove_device(device_fingerprint(2), PASSWORD.into()).await,
            _ => sign_in(&url).await,
        };
        let bearer = load_session_from_store().unwrap().unwrap().bearer;
        if saved(&url) != both(&newer) || (command != "sign in" && bearer != "renewed meanwhile") {
            faults.push((command, saved(&url)[0].0, saved(&url)[1].0));
        }
    }
    clear_session().unwrap();
    assert!(faults.is_empty(), "saved went back: {faults:?}");
}

/// The commands that upload a list: approve, remove, and a sign-in with the recovery code, which
/// adds the device itself.
const UPLOADERS: [&str; 3] = ["approve", "remove", "recover"];

/// Longer means that a silent relay is waited for without the limit of a renewal.
async fn in_time<T>(command: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(45), command)
        .await
        .expect("waits too long")
}

/// Runs `command` on a device that knows list 7, against `relay`, which has that list.
async fn upload_with(
    command: &str,
    relay: Relay,
) -> (Result<SyncStatusDto, String>, String, Arc<Mutex<Relay>>) {
    let known = list(7, &[1, 2]);
    let (url, relay) = serve(Relay {
        list: Some(known.clone()),
        devices: vec![(3, "pending")],
        ..relay
    });
    signed_in(&url, &known);
    let result = in_time(async {
        match command {
            "approve" => sync_approve_device(device_fingerprint(3)).await,
            "remove" => sync_remove_device(device_fingerprint(2), PASSWORD.into()).await,
            _ => {
                // Not on the list, whatever a test before this one left behind.
                let own = Uuid::from_u128(44);
                store_identity(&DeviceIdentity {
                    client_id: own,
                    device_sk_b64: B64.encode([44u8; 32]),
                })
                .unwrap();
                relay.lock().unwrap().waiting = Some(own);
                recover(&url).await
            }
        }
    })
    .await;
    (result, url, relay)
}

/// The relay stored the list and its reply was lost, or the upload never arrived: the command
/// finds out which, and succeeds.
#[tokio::test]
async fn an_upload_without_a_reply_still_succeeds() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for command in UPLOADERS {
        for (uploads, sent) in [
            (vec![Upload::ReplyLost], 1),
            (
                vec![Upload::ReplyLostBehindProxy("500 Internal Server Error")],
                1,
            ),
            (vec![Upload::ReplyLostBehindProxy("502 Bad Gateway")], 1),
            (vec![Upload::ReplyLostBehindProxy("524 Timeout")], 1),
            (vec![Upload::Silent], 1),
            (vec![Upload::NeverArrives], 2),
            (vec![Upload::NeverArrives, Upload::ReplyLost], 2),
            (vec![Upload::NeverArrives, Upload::Overtaken], 2),
        ] {
            let relay = Relay {
                uploads,
                ..Default::default()
            };
            let (result, url, relay) = upload_with(command, relay).await;
            if let Err(e) = result {
                panic!("{command}: {e}");
            }
            assert_eq!(relay.lock().unwrap().uploaded, vec![8; sent], "{command}");
            assert_eq!(saved(&url), both(&served(&relay)), "{command}");
        }
    }
    clear_session().unwrap();
}

/// Without a reply and without a way to find out, or when another device changed the list, the
/// command fails, saves nothing and sends nothing over the other list.
#[tokio::test]
async fn an_upload_without_a_reply_overwrites_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    for command in UPLOADERS {
        // The same counter as this device's own upload, and one past it.
        for other in [list(8, &[1, 2, 5]), list(9, &[1, 2, 5])] {
            let relay = Relay {
                uploads: vec![Upload::LostToAnother(other.clone())],
                ..Default::default()
            };
            let (result, url, relay) = upload_with(command, relay).await;
            assert!(result.is_err(), "{command}");
            assert_eq!(relay.lock().unwrap().uploaded, [8], "{command}");
            assert_eq!(
                fingerprint_of(&served(&relay)),
                fingerprint_of(&other),
                "{command}"
            );
            assert_eq!(saved(&url), both(&known), "{command}");
        }
        // The same list with a signature this device didn't make, or its signature on another.
        for served in [Upload::ServedWithAnotherSignature, Upload::ServedChanged] {
            let relay = Relay {
                uploads: vec![served],
                ..Default::default()
            };
            let (result, url, relay) = upload_with(command, relay).await;
            assert!(result.is_err(), "{command}");
            assert_eq!(relay.lock().unwrap().uploaded, [8], "{command}");
            assert_eq!(saved(&url), both(&known), "{command}");
        }
        // No upload arrives: it is sent twice, not more.
        let relay = Relay {
            uploads: vec![Upload::NeverArrives, Upload::NeverArrives],
            ..Default::default()
        };
        let (result, url, relay) = upload_with(command, relay).await;
        assert!(result.is_err(), "{command}");
        assert_eq!(relay.lock().unwrap().uploaded, [8, 8], "{command}");
        assert_eq!(saved(&url), both(&known), "{command}");
        // The list can't be read again. A recovery gets its first list with the sign-in.
        let relay = Relay {
            uploads: vec![Upload::ReplyLost],
            reads_answered: usize::from(command != "recover"),
            reads_lost: 1,
            ..Default::default()
        };
        let (result, url, relay) = upload_with(command, relay).await;
        assert!(result.is_err(), "{command}");
        assert_eq!(relay.lock().unwrap().uploaded, [8], "{command}");
        assert_eq!(saved(&url), both(&known), "{command}");
    }
    // The list can't be read at the start.
    for command in ["approve", "remove"] {
        let relay = Relay {
            reads_lost: 1,
            ..Default::default()
        };
        let (result, url, relay) = upload_with(command, relay).await;
        assert!(result.is_err(), "{command}");
        assert!(relay.lock().unwrap().uploaded.is_empty(), "{command}");
        assert_eq!(saved(&url), both(&known), "{command}");
    }
    clear_session().unwrap();
}

/// Another device's upload that won the same counter is ordinary: the next read finds a newer
/// list and the command goes on.
#[tokio::test]
async fn a_concurrent_upload_moves_on() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = Relay {
        uploads: vec![Upload::Conflict(list(8, &[1, 2, 5]))],
        ..Default::default()
    };
    let (result, url, relay) = upload_with("approve", relay).await;
    result.unwrap();
    assert_eq!(served(&relay).counter, 9);
    assert_eq!(saved(&url), both(&served(&relay)));
    clear_session().unwrap();
}

/// A server restored from a backup and then changed serves another list at the saved counter.
/// The person is told, nothing changes, and after signing in again they can take exactly that
/// list. No other list is taken that way.
#[tokio::test]
async fn after_a_restore_the_person_can_take_the_servers_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(9, &[1, 2, 4])),
        devices: vec![(3, "pending")],
        ..Default::default()
    });
    signed_in(&url, &list(9, &[1, 2]));
    let refused = sync_approve_device(device_fingerprint(3))
        .await
        .err()
        .expect("refused");
    assert!(refused.contains("doesn't match"), "{refused}");
    assert!(
        refused.ends_with("from a backup, sign in again."),
        "{refused}"
    );

    clear_session().unwrap();
    let refused = sign_in(&url).await.err().expect("refused");
    assert_eq!(refused, saved_list::ListRefused::Different.sentence());
    assert!(load_session_from_store().unwrap().is_none());

    // Taken only for the list it was refused for.
    sync_accept_device_list(false).unwrap();
    relay.lock().unwrap().list = Some(list(9, &[1, 2, 6]));
    assert!(sign_in(&url).await.is_err());

    relay.lock().unwrap().list = Some(list(9, &[1, 2, 4]));
    assert!(
        sign_in(&url).await.is_err(),
        "refused again until accepted again"
    );
    sync_accept_device_list(false).unwrap();
    sign_in(&url).await.unwrap();
    assert_eq!(saved(&url), both(&list(9, &[1, 2, 4])));
    sync_approve_device(device_fingerprint(3)).await.unwrap();
    assert_eq!(saved(&url), both(&served(&relay)));
    clear_session().unwrap();
    assert!(
        sync_accept_device_list(false).is_err(),
        "nothing to accept without a refused sign-in"
    );
}

/// An anchor saved under another spelling of the address or email is found.
#[tokio::test]
async fn an_anchor_under_another_spelling_is_found() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);

    // An install that is signed in, with the anchor only under the earlier name.
    let email = "DÉVICE-list@example.test";
    let (url, relay) = serve(Relay {
        list: Some(list(7, &[1, 2, 4])),
        devices: vec![(3, "pending")],
        ..Default::default()
    });
    let s = session(&url, email, &known);
    store_session(&s).unwrap();
    store_under(&earlier_name(&url, email), &anchor(77, SALT, &known));
    // The session alone would allow it; the earlier anchor doesn't.
    let mut only_session = s.clone();
    only_session.roster_counter = 6;
    store_session(&only_session).unwrap();
    assert!(sync_approve_device(device_fingerprint(3)).await.is_err());
    // It keeps working: the honest list is taken and saved under the current name.
    relay.lock().unwrap().list = Some(known.clone());
    sync_approve_device(device_fingerprint(3)).await.unwrap();
    let now = load_account_anchor(&url, email).unwrap().unwrap();
    assert_eq!(now.roster_counter, 8);

    // Signed out, then signed in with other capitals and a final slash.
    let (url, relay) = serve(Relay {
        list: Some(list(7, &[1, 2, 4])),
        ..Default::default()
    });
    signed_in(&url, &known);
    clear_session().unwrap();
    let refused = sign_in_as(&format!("{url}/"), "Device-List@Example.TEST")
        .await
        .err()
        .expect("refused");
    assert_eq!(refused, saved_list::ListRefused::Different.sentence());
    relay.lock().unwrap().list = Some(list(8, &[1, 2, 4]));
    sign_in_as(&format!("{url}/"), "Device-List@Example.TEST")
        .await
        .unwrap();
    clear_session().unwrap();
}

/// The spellings of one relay and email that earlier versions saved anchors under.
#[test]
fn the_spellings_of_one_account() {
    let _slot = tests::SESSION_SLOT.blocking_lock();
    let other = [4u8; 16];
    for (typed, email, now, now_email) in [
        (
            "https://Relay-A.example.COM.:443/",
            "Ünal@Example.com",
            "https://relay-a.example.com",
            "ünal@example.com",
        ),
        (
            "https://bücher-a.example/sync/",
            "a@example.com",
            "https://BÜCHER-a.example/sync",
            "A@EXAMPLE.COM",
        ),
        // An install whose address has a non-ASCII capital keeps finding its anchor.
        (
            "https://BÜCHER-c.example",
            "c@example.com",
            "https://BÜCHER-c.example",
            "c@example.com",
        ),
        (
            "http://relay-b.example:80",
            "ÉMILE@example.com",
            "http://relay-b.example/",
            "émile@example.com",
        ),
    ] {
        saved_list::clear_account_anchor(now, now_email).unwrap();
        store_under(
            &earlier_name(typed, email),
            &anchor(77, SALT, &list(1, &[1])),
        );
        assert!(
            saved_list::salt_is_unexpected(now, now_email, &other).unwrap(),
            "{typed}"
        );
        assert!(
            !saved_list::salt_is_unexpected(now, now_email, &SALT).unwrap(),
            "{typed}"
        );
        saved_list::clear_account_anchor(now, now_email).unwrap();
        assert!(
            !saved_list::salt_is_unexpected(now, now_email, &other).unwrap(),
            "{typed}"
        );
    }
}

/// Two anchors for one account with different salts can't both be right: sign-in stops. A relay
/// that was set up again has another account, with its own salt, and either is accepted.
#[test]
fn anchors_that_disagree() {
    let _slot = tests::SESSION_SLOT.blocking_lock();
    let (url, email) = ("https://anchors-disagree.example", "a@example.com");
    let other = [4u8; 16];
    saved_list::clear_account_anchor(url, email).unwrap();
    store_under(
        &earlier_name(&format!("{url}:443"), email),
        &anchor(77, SALT, &list(1, &[1])),
    );
    store_under(
        &earlier_name(&format!("{url}."), email),
        &anchor(88, other, &list(1, &[1])),
    );
    assert!(!saved_list::salt_is_unexpected(url, email, &SALT).unwrap());
    assert!(!saved_list::salt_is_unexpected(url, email, &other).unwrap());
    assert!(saved_list::salt_is_unexpected(url, email, &[5; 16]).unwrap());
    store_under(
        &earlier_name(&format!("{url}/"), email),
        &anchor(77, other, &list(1, &[1])),
    );
    assert!(saved_list::salt_is_unexpected(url, email, &SALT).unwrap());
    saved_list::clear_account_anchor(url, email).unwrap();
}

/// A list signed for another account than the one the relay signs this device in to is not
/// saved, because what it is compared with is looked up by that account.
#[tokio::test]
async fn a_list_for_another_account_is_refused_at_sign_in() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut elsewhere = list(1, &[1, 2]);
    elsewhere.tenant_id = Uuid::from_u128(88);
    let (url, relay) = serve(Relay {
        list: Some(elsewhere),
        ..Default::default()
    });
    // The dev store outlives a run, and a port can come back: start from nothing saved.
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    let _ = clear_session();
    assert!(
        sign_in(&url).await.is_err(),
        "nothing saved to compare with"
    );
    assert!(load_session_from_store().unwrap().is_none());

    // The first list of an account is signed before the relay assigns the tenant.
    let mut first = list(0, &[2]);
    first.tenant_id = Uuid::nil();
    relay.lock().unwrap().list = Some(first);
    sign_in(&url).await.unwrap();
    clear_session().unwrap();

    // Only an account's first list names no tenant.
    let mut later = list(2, &[2]);
    later.tenant_id = Uuid::nil();
    relay.lock().unwrap().list = Some(later);
    assert!(sign_in(&url).await.is_err());

    // Every saved anchor of the address counts for it, also one of another tenant.
    let (url, relay) = serve(Relay {
        list: Some(list(3, &[1, 2])),
        ..Default::default()
    });
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    store_under(
        &saved_list::anchor_account_name(&url, EMAIL),
        &anchor(88, SALT, &list(3, &[1, 2])),
    );
    let mut first = list(0, &[2]);
    first.tenant_id = Uuid::nil();
    relay.lock().unwrap().list = Some(first);
    assert!(sign_in(&url).await.is_err());
}

/// A token renewed while a command waits for the relay is kept when the command saves.
#[tokio::test]
async fn a_token_renewed_meanwhile_is_kept() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for command in ["approve", "remove"] {
        let (url, relay) = serve(Relay {
            list: Some(list(6, &[1, 2])),
            devices: vec![(3, "pending")],
            ..Default::default()
        });
        signed_in(&url, &list(5, &[1, 2]));
        relay.lock().unwrap().meanwhile = Some(Box::new(|| {
            update_session(|s| s.bearer = "renewed meanwhile".into()).unwrap();
        }));
        let result = match command {
            "approve" => sync_approve_device(device_fingerprint(3)).await,
            _ => sync_remove_device(device_fingerprint(2), PASSWORD.into()).await,
        };
        assert!(result.is_ok(), "{command}");
        let s = load_session_from_store().unwrap().unwrap();
        assert_eq!(s.bearer, "renewed meanwhile", "{command}");
        assert_eq!(saved(&url), both(&served(&relay)), "{command}");
    }
    clear_session().unwrap();
}

/// Before the person takes a refused list, they see its devices: which are new, and which come
/// back after this device saw them removed. Bringing one back is their explicit choice.
#[tokio::test]
async fn the_restore_prompt_shows_what_changes() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2, 3])),
        ..Default::default()
    });
    signed_in(&url, &list(5, &[1, 2, 3]));
    sync_remove_device(device_fingerprint(3), PASSWORD.into())
        .await
        .unwrap();
    assert_eq!(served(&relay).counter, 6);

    // Restored to before the removal, then changed: device 3 is back, 4 is new, 2 is gone.
    relay.lock().unwrap().list = Some(list(6, &[1, 3, 4]));
    clear_session().unwrap();
    assert!(sign_in(&url).await.is_err());
    let shown = sync_refused_device_list().expect("a refused list");
    let marks: Vec<_> = shown
        .devices
        .iter()
        .map(|d| (d.name.as_str(), d.mark))
        .collect();
    use saved_list::ServedDeviceMark::{Known, New, Removed};
    assert_eq!(
        marks,
        [
            ("Device 1", Known),
            ("Device 3", Removed),
            ("Device 4", New)
        ]
    );
    assert_eq!(shown.missing, ["Device 2"]);
    assert!(shown.saved_members_known && shown.brings_back_removed);

    assert!(
        sync_accept_device_list(false).is_err(),
        "not without consent"
    );
    assert!(sign_in(&url).await.is_err(), "still refused");
    sync_accept_device_list(true).unwrap();
    sign_in(&url).await.unwrap();
    let now = load_account_anchor(&url, EMAIL).unwrap().unwrap();
    assert_eq!(now.roster_counter, 6);
    // Device 3 came back by the person's choice; device 2 left this list.
    let removed: Vec<_> = now.removed.iter().map(|d| d.label.as_str()).collect();
    assert_eq!(removed, ["Device 2"]);
    clear_session().unwrap();

    // An anchor from an earlier version doesn't know the saved list's devices.
    let (url, _relay) = serve(Relay {
        list: Some(list(4, &[1, 2])),
        ..Default::default()
    });
    store_under(
        &saved_list::anchor_account_name(&url, EMAIL),
        &anchor(77, SALT, &list(4, &[1])),
    );
    assert!(sign_in(&url).await.is_err());
    let shown = sync_refused_device_list().unwrap();
    assert!(!shown.saved_members_known && !shown.brings_back_removed);
    assert!(shown.devices.iter().all(|d| d.mark == Known) && shown.missing.is_empty());
}

/// A relay can show the "set up again" screen whenever it likes, by serving another salt. If the
/// person then forgets the account and signs in with the password, and the relay serves the
/// real account with an old list, the list is still compared with the saved one and its
/// removed devices. A relay that was really set up again has another tenant and salt, and a
/// list past its first is taken.
#[tokio::test]
async fn forgetting_after_a_fake_salt_keeps_the_saved_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2, 3])),
        ..Default::default()
    });
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    signed_in(&url, &list(5, &[1, 2, 3]));
    // Device 3 was stolen and removed.
    sync_remove_device(device_fingerprint(3), PASSWORD.into())
        .await
        .unwrap();
    clear_session().unwrap();

    relay.lock().unwrap().salt = Some([8; 16]);
    let begun = sync_login_begin(url.clone(), EMAIL.into()).await.unwrap();
    assert!(begun.salt_mismatch);
    // "The server was set up again", then "Forget this account on this device".
    sync_forget_account(url.clone(), EMAIL.into()).unwrap();
    {
        let mut relay = relay.lock().unwrap();
        relay.salt = None;
        relay.list = Some(list(5, &[1, 2, 3]));
    }
    assert!(sign_in(&url).await.is_err(), "the old list is refused");
    let shown = sync_refused_device_list().expect("the restore prompt");
    let device_3 = shown.devices.iter().find(|d| d.name == "Device 3").unwrap();
    assert_eq!(device_3.mark, saved_list::ServedDeviceMark::Removed);
    assert!(
        sync_accept_device_list(false).is_err(),
        "not without consent"
    );
    assert!(load_session_from_store().unwrap().is_none());

    // The signup list names no tenant, so the relay can give any tenant with it. The salt is
    // still the real one, or the vault key that signed the list would not unwrap.
    {
        let mut relay = relay.lock().unwrap();
        relay.tenant = Some(99);
        relay.list = Some(SignedRoster {
            tenant_id: Uuid::nil(),
            ..list(0, &[1, 3])
        });
    }
    assert!(sign_in(&url).await.is_err(), "the signup list is refused");
    assert!(load_session_from_store().unwrap().is_none());

    // A relay that was really set up again: another tenant, salt and list.
    let fresh = SignedRoster {
        tenant_id: Uuid::from_u128(78),
        ..list(1, &[1])
    };
    {
        let mut relay = relay.lock().unwrap();
        relay.salt = Some([8; 16]);
        relay.vault_key = Some(OTHER_KEY);
        relay.tenant = Some(78);
        relay.list = Some(fresh.clone());
    }
    let begun = sync_login_begin(url.clone(), EMAIL.into()).await.unwrap();
    assert!(
        !begun.salt_mismatch,
        "the forgotten salt no longer stops it"
    );
    sync_login_finish(PASSWORD.into()).await.unwrap();
    let now = load_account_anchor(&url, EMAIL).unwrap().unwrap();
    assert_eq!(
        (now.tenant_id, now.roster_counter),
        (Uuid::from_u128(78), 1)
    );
    assert!(!now.forgotten && now.removed.is_empty());
    clear_session().unwrap();
}

async fn recover(url: &str) -> Result<SyncStatusDto, String> {
    let code = data_encoding::BASE32_NOPAD.encode(&RECOVERY);
    sync_recover(url.into(), EMAIL.into(), code).await
}

/// The password or the recovery code was typed here: a pairing that waits for its answer is
/// dropped and its sign-in ended, and the fingerprints enrolled now are saved (CRYPTO_SPEC
/// §15.4, PD1).
#[tokio::test]
async fn signing_in_and_recovering_drop_a_staged_pairing_and_save_the_fingerprints() {
    use pairing_check::platform::{FakeReader, READER};
    const SAVED_SET: &str = "biometric-set-v1";
    let _slot = tests::SESSION_SLOT.lock().await;
    for command in ["sign in", "recover"] {
        let known = list(5, &[1]);
        let (url, relay) = serve(Relay {
            list: Some(known.clone()),
            ..Default::default()
        });
        saved_list::clear_account_anchor(&url, EMAIL).unwrap();
        clear_session().unwrap();
        pairing_staged::write_staged(&pairing_staged::StagedRecord {
            session: Session {
                refresh_token: Some("staged".into()),
                ..session(&url, EMAIL, &known)
            },
            roster: known,
            number: "123456".into(),
            name: "Kitchen PC".into(),
            started_with: None,
            new_identity: false,
            confirmed: false,
            renewed_at: pairing_staged::unix_now(),
        })
        .unwrap();
        let _ = store_delete(SAVED_SET, DELETE_REASON_OVERWRITE);
        *READER.lock().unwrap() = Some(FakeReader {
            set: Some(b"enrolled at sign-in".to_vec()),
            matches: true,
            ..Default::default()
        });

        let result = match command {
            "sign in" => sign_in(&url).await,
            _ => recover(&url).await,
        };
        *READER.lock().unwrap() = None;
        let set = store_get(SAVED_SET).unwrap();
        let _ = store_delete(SAVED_SET, DELETE_REASON_OVERWRITE);
        let staged = pairing_staged::has_staged();
        let _ = pairing_staged::delete_staged();

        result.unwrap();
        assert!(!staged, "{command}: the staged pairing stays");
        assert!(set.is_some(), "{command}: the fingerprints aren't saved");
        // Ended in the background.
        for _ in 0..200 {
            if !relay.lock().unwrap().signed_out.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(relay.lock().unwrap().signed_out, ["staged"], "{command}");
        clear_session().unwrap();
    }
}

/// A recovery code unwraps the vault key without the salt, so a relay can answer it with any
/// tenant and salt. After a fake salt and Forget, it still can't bring back a removed device
/// without the restore prompt, with an unnamed first list or a list it names for another
/// tenant. A relay that was really set up again is still taken.
#[tokio::test]
async fn recovery_after_forget_does_not_bring_back_a_removed_device() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2, 3])),
        ..Default::default()
    });
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    signed_in(&url, &list(5, &[1, 2, 3]));
    sync_remove_device(device_fingerprint(3), PASSWORD.into())
        .await
        .unwrap();
    clear_session().unwrap();
    relay.lock().unwrap().salt = Some([8; 16]);
    assert!(
        sync_login_begin(url.clone(), EMAIL.into())
            .await
            .unwrap()
            .salt_mismatch
    );
    sync_forget_account(url.clone(), EMAIL.into()).unwrap();

    use saved_list::ServedDeviceMark::Removed;
    let first = SignedRoster {
        tenant_id: Uuid::nil(),
        ..list(0, &[1, 3])
    };
    let named = SignedRoster {
        tenant_id: Uuid::from_u128(99),
        ..list(9, &[1, 3])
    };
    for (name, served) in [("first list", first), ("list of tenant 99", named)] {
        // Under the key of the forgotten account it is no other account, whatever it says.
        {
            let mut relay = relay.lock().unwrap();
            relay.tenant = Some(99);
            relay.vault_key = None;
            relay.list = Some(served);
        }
        let told = recover(&url).await.err();
        let another = yapstack_sync_client::device_list::LIST_OF_ANOTHER_ACCOUNT;
        assert_eq!(told.as_deref(), Some(another), "{name}");
        assert!(sync_refused_device_list().is_none(), "{name}");
        relay.lock().unwrap().vault_key = Some(OTHER_KEY);
        assert!(recover(&url).await.is_err(), "{name}");
        let shown = sync_refused_device_list().expect("the restore prompt");
        let device_3 = shown.devices.iter().find(|d| d.name == "Device 3").unwrap();
        assert_eq!(device_3.mark, Removed, "{name}");
        assert!(sync_accept_device_list(false).is_err(), "{name}");
        assert!(load_session_from_store().unwrap().is_none(), "{name}");
    }

    // Really set up again: another tenant and salt, and the removed device is not on it.
    {
        let mut relay = relay.lock().unwrap();
        relay.tenant = Some(78);
        relay.list = Some(SignedRoster {
            tenant_id: Uuid::from_u128(78),
            ..list(1, &[1, 4])
        });
    }
    recover(&url).await.unwrap();
    let s = load_session_from_store().unwrap().unwrap();
    assert_eq!(s.tenant_id, Uuid::from_u128(78));
    clear_session().unwrap();
}

/// A server set up again whose account still has its first list: that list can't show its
/// account, so it is compared with the forgotten one and refused, and the person can take it.
#[tokio::test]
async fn a_new_account_still_on_its_first_list_needs_the_prompt() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2])),
        ..Default::default()
    });
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    signed_in(&url, &list(5, &[1, 2]));
    clear_session().unwrap();
    sync_forget_account(url.clone(), EMAIL.into()).unwrap();
    {
        let mut relay = relay.lock().unwrap();
        relay.salt = Some([8; 16]);
        relay.tenant = Some(78);
        relay.vault_key = Some(OTHER_KEY);
        relay.list = Some(SignedRoster {
            tenant_id: Uuid::nil(),
            ..list(0, &[1])
        });
    }
    assert!(sign_in(&url).await.is_err());
    let shown = sync_refused_device_list().unwrap();
    assert!(!shown.brings_back_removed && shown.other_key);
    sync_accept_device_list(true).unwrap();
    sign_in(&url).await.unwrap();
    let now = load_account_anchor(&url, EMAIL).unwrap().unwrap();
    assert_eq!(
        (now.tenant_id, now.roster_counter),
        (Uuid::from_u128(78), 0)
    );
    clear_session().unwrap();
}

/// A removed device approved again from another device: the newer list brings it back. This
/// install saw the removal, and can't tell this from the removed device signing a list itself
/// (it still holds the vault key), so it asks, with wording that doesn't mention a backup.
#[tokio::test]
async fn a_device_approved_again_is_asked_about_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2, 3])),
        ..Default::default()
    });
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    signed_in(&url, &list(5, &[1, 2, 3]));
    sync_remove_device(device_fingerprint(3), PASSWORD.into())
        .await
        .unwrap();
    clear_session().unwrap();

    relay.lock().unwrap().list = Some(list(7, &[1, 2, 3]));
    let refused = sign_in(&url).await.err().expect("asked first");
    assert_eq!(
        refused,
        saved_list::ListRefused::BringsBackRemoved.sentence()
    );
    let shown = sync_refused_device_list().unwrap();
    assert!(shown.brings_back_removed && shown.missing.is_empty());
    sync_accept_device_list(true).unwrap();
    sign_in(&url).await.unwrap();
    let now = load_account_anchor(&url, EMAIL).unwrap().unwrap();
    assert_eq!(now.roster_counter, 7);
    assert!(now.removed.is_empty(), "asked about once");
    clear_session().unwrap();
}

// ----- The vault key the saved list was signed with (CRYPTO_SPEC §16.2) -----

const OTHER_KEY: [u8; 32] = [8; 32];

/// Another device changed the account's key while this one had the list open: before it is read,
/// and between reading it and the upload.
#[tokio::test]
async fn approving_and_removing_go_on_under_the_accounts_new_key() {
    use yapstack_crypto::rotation::{seal_envelope, Recipient};
    let _slot = tests::SESSION_SLOT.lock().await;
    let public = ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key();
    let with_own_key = |mut list: SignedRoster| {
        list.devices[0].ed25519_pub = B64.encode(public.to_bytes());
        list
    };
    let tenant = Uuid::from_u128(77);
    let mut changed = with_own_key(list(6, &[1, 2]));
    changed.vault_key_epoch = 1;
    let (device_list, signature, _) = sign_roster_for_upload(&changed, &OTHER_KEY).unwrap();
    let id = Uuid::from_u128(1);
    let me = Recipient {
        client_id: id.as_bytes(),
        public_key: &public.to_bytes(),
    };
    let envelope = seal_envelope(tenant.as_bytes(), 0, &KEY, &OTHER_KEY, &me).unwrap();
    let mut earlier = Keyring::new();
    earlier.add(0, &KEY);
    let earlier = earlier.seal(&OTHER_KEY, tenant.as_bytes(), 1).unwrap();
    let keys = serde_json::json!({
        "vault_key_epoch": 1, "device_list": device_list, "signature": signature,
        "wrapped_keyring": B64.encode(earlier),
        "envelopes": [{ "from_epoch": 0, "to_epoch": 1, "envelope": B64.encode(envelope) }],
    });

    for command in ["approve", "remove"] {
        for meanwhile in [false, true] {
            let before = with_own_key(list(5, &[1, 2]));
            let (url, relay) = serve(Relay {
                list: Some(before.clone()),
                devices: vec![(1, "active"), (2, "active"), (3, "pending")],
                ..Default::default()
            });
            signed_in(&url, &before);
            let change = {
                let (relay, changed, keys) = (relay.clone(), changed.clone(), keys.clone());
                move || {
                    let mut relay = relay.lock().unwrap();
                    (relay.list, relay.vault_key) = (Some(changed.clone()), Some(OTHER_KEY));
                    relay.keys = Some(keys.clone());
                }
            };
            if meanwhile {
                // The hook runs with the relay locked, so the change waits for its answer.
                let hook = move || {
                    std::thread::spawn(change.clone());
                    std::thread::sleep(std::time::Duration::from_millis(50));
                };
                relay.lock().unwrap().meanwhile = Some(Box::new(hook));
            } else {
                change();
            }
            match command {
                "approve" => sync_approve_device(device_fingerprint(3)).await,
                _ => sync_remove_device(device_fingerprint(2), PASSWORD.into()).await,
            }
            .unwrap();
            let case = format!("{command}, meanwhile: {meanwhile}");
            let now = served(&relay);
            assert_eq!((now.counter, now.vault_key_epoch), (7, 1), "{case}");
            let expected = if command == "approve" { 3 } else { 1 };
            assert_eq!(now.devices.len(), expected, "{case}");
            assert_eq!(relay.lock().unwrap().uploaded, [7], "{case}");
            let s = load_session().unwrap().unwrap();
            assert_eq!((s.epoch, s.vault_key().unwrap()), (1, OTHER_KEY), "{case}");
            assert!(s.keyring_b64.is_some(), "{case}");
            assert_eq!(saved_key(&url), (key_of(&OTHER_KEY), 1), "{case}");
            clear_session().unwrap();
        }
    }
}

/// Sync stops when this device can't take the account's key. The command, the status and a
/// failed sign-in say why, and nobody is asked twice to sign in again.
#[tokio::test]
async fn a_device_that_cannot_take_the_new_key_says_why() {
    use KeyStopKind::*;
    let _slot = tests::SESSION_SLOT.lock().await;
    let stop = || async { sync_status().await.unwrap().key_stop.map(|s| s.kind) };
    let remove = || async {
        sync_remove_device(device_fingerprint(2), PASSWORD.into())
            .await
            .err()
            .unwrap()
    };
    let at_epoch = |epoch: u32| SignedRoster {
        vault_key_epoch: epoch,
        ..list(6, &[1, 2])
    };
    // What the relay says about a key that no envelope leads to.
    let unproven = |epoch: u32| {
        let (device_list, signature, _) =
            sign_roster_for_upload(&at_epoch(epoch), &OTHER_KEY).unwrap();
        serde_json::json!({
            "vault_key_epoch": epoch, "device_list": device_list, "signature": signature,
            "wrapped_keyring": B64.encode([1; 80]), "envelopes": [],
        })
    };
    let (url, relay) = serve(Relay {
        list: Some(at_epoch(2)),
        devices: vec![(1, "active"), (2, "active")],
        vault_key: Some(OTHER_KEY),
        keys: Some(unproven(2)),
        ..Default::default()
    });
    start_clean(&url);
    signed_in(&url, &list(5, &[1, 2]));
    let newer_keys = |s: &mut Session| {
        s.epoch = 1;
        let mut earlier = Keyring::new();
        earlier.add(0, &[1; 32]);
        s.set_keyring(&earlier);
    };
    update_session(newer_keys).unwrap();
    assert_eq!(stop().await, None);

    assert_eq!(remove().await, NotConfirmed.sentence());
    assert_eq!(stop().await, Some(NotConfirmed));
    let said = sync_status().await.unwrap().key_stop.unwrap().message;
    assert_eq!(said, NotConfirmed.sentence());

    // Signing in again finds a key that this device's isn't an earlier one of.
    assert_eq!(sign_in(&url).await.err().unwrap(), OtherKey.sentence());
    assert_eq!(stop().await, Some(OtherKey));
    assert_eq!(remove().await, OtherKey.sentence());
    assert_eq!(stop().await, Some(OtherKey));

    // The relay is restored from before the change.
    update_session(|s| s.epoch = 3).unwrap();
    assert_eq!(remove().await, RelayWentBack.sentence());
    assert_eq!(sign_in(&url).await.err().unwrap(), OtherKey.sentence());
    assert_eq!(stop().await, Some(RelayWentBack));

    clear_session().unwrap();
    signed_in(&url, &list(5, &[1, 2]));
    assert_eq!(stop().await, None, "signing out ends it");

    // An account that never changed its key: what it is told stays, and nothing stops.
    {
        let mut relay = relay.lock().unwrap();
        (relay.list, relay.keys) = (Some(at_epoch(0)), Some(unproven(0)));
    }
    assert_eq!(remove().await, LIST_NOT_SIGNED_BY_KEY);
    assert_eq!(stop().await, None);
    clear_session().unwrap();
}

/// The relay is restored from before a key change, and then gets its right data back.
#[tokio::test]
async fn a_removal_that_works_again_ends_the_stop() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let tenant = Uuid::from_u128(77);
    let at_epoch = |epoch: u32| SignedRoster {
        vault_key_epoch: epoch,
        ..list(6, &[1, 2])
    };
    let mut earlier = Keyring::new();
    earlier.add(0, &KEY);
    let keys = |epoch: u32, key: &[u8; 32]| {
        let (device_list, signature, _) = sign_roster_for_upload(&at_epoch(epoch), key).unwrap();
        // Epoch 0 has no earlier keys.
        let keyring = (epoch > 0).then(|| earlier.seal(key, tenant.as_bytes(), epoch).unwrap());
        serde_json::json!({
            "vault_key_epoch": epoch, "device_list": device_list, "signature": signature,
            "wrapped_keyring": keyring.map(|k| B64.encode(k)), "envelopes": [],
        })
    };
    let (url, relay) = serve(Relay {
        list: Some(at_epoch(0)),
        devices: vec![(1, "active"), (2, "active")],
        keys: Some(keys(0, &KEY)),
        ..Default::default()
    });
    start_clean(&url);
    signed_in(&url, &list(5, &[1, 2]));
    update_session(|s| {
        (s.epoch, s.vault_key_b64) = (1, B64.encode(OTHER_KEY));
        s.set_keyring(&earlier);
    })
    .unwrap();
    let remove = || sync_remove_device(device_fingerprint(2), PASSWORD.into());

    let said = remove().await.err().unwrap();
    assert_eq!(said, KeyStopKind::RelayWentBack.sentence());
    assert_eq!(key_stop(), Some(KeyStopKind::RelayWentBack));

    {
        let mut relay = relay.lock().unwrap();
        (relay.list, relay.vault_key) = (Some(at_epoch(1)), Some(OTHER_KEY));
        relay.keys = Some(keys(1, &OTHER_KEY));
    }
    assert!(remove().await.unwrap().key_stop.is_none());
    clear_session().unwrap();
}

/// The person signs in again, and the relay's earlier keys hold this device's key.
#[tokio::test]
async fn signing_in_again_ends_the_stop() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(Relay {
        list: Some(list(6, &[1, 2])),
        devices: vec![(1, "active"), (2, "active")],
        ..Default::default()
    });
    start_clean(&url);
    signed_in(&url, &list(5, &[1, 2]));
    update_session(|s| s.epoch = 1).unwrap();
    // No answer to `GET /account/keys`: the relay is from before key changes.
    let refused = yapstack_sync_client::saved_list::follow_with_saved_lists(&DesktopStore)
        .await
        .err()
        .unwrap();
    assert!(
        matches!(
            refused,
            yapstack_sync_client::key_follow::FollowError::RelayWentBack { .. }
        ),
        "{refused:?}"
    );
    assert!(key_stop().is_some());
    update_session(|s| s.epoch = 0).unwrap();
    assert!(sign_in(&url).await.unwrap().key_stop.is_none());
    clear_session().unwrap();
}

fn key_of(vault_key: &[u8; 32]) -> Option<String> {
    Some(B64.encode(roster_verifying_pub(vault_key)))
}

fn saved_key(url: &str) -> (Option<String>, u32) {
    let a = load_account_anchor(url, EMAIL).unwrap().unwrap();
    (a.list_key, a.epoch)
}

/// What the app does with the store when it starts.
fn start_again() {
    reset_cache_for_test();
    settle_store_at_start();
}

async fn sign_in_or_recover(url: &str, way: &str) -> Result<SyncStatusDto, String> {
    match way {
        "sign in" => sign_in(url).await,
        _ => recover(url).await,
    }
}

/// An account that comes back with another vault key gets the restore prompt and its separate
/// confirmation, whatever its epoch and counter say, and nothing is saved before that.
#[tokio::test]
async fn another_vault_key_needs_the_separate_confirmation() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    // One case with a password, because stretching it takes seconds in a debug build.
    let cases = [
        ("sign in", 9, 0),
        ("recover", 9, 0),
        ("recover", 9, 1),
        ("recover", 7, 0),
        ("recover", 3, 0),
    ];
    for (way, counter, epoch) in cases {
        let case = format!("{way}, counter {counter}, epoch {epoch}");
        let served = SignedRoster {
            vault_key_epoch: epoch,
            ..list(counter, &[1, 2])
        };
        let (url, relay) = serve(Relay {
            list: Some(served.clone()),
            vault_key: Some(OTHER_KEY),
            ..Default::default()
        });
        start_clean(&url);
        signed_in(&url, &known);
        clear_session().unwrap();
        let refused = sign_in_or_recover(&url, way).await.err().expect(&case);
        assert_eq!(refused, saved_list::ListRefused::OtherKey.sentence());
        assert!(load_session_from_store().unwrap().is_none(), "{case}");
        assert_eq!(saved_key(&url), (key_of(&KEY), 0), "{case}");
        let shown = sync_refused_device_list().expect(&case);
        assert!(shown.other_key && !shown.brings_back_removed, "{case}");
        assert!(sync_accept_device_list(false).is_err(), "{case}");

        // Taken with that key only, not the same list signed with a third one.
        sync_accept_device_list(true).unwrap();
        relay.lock().unwrap().vault_key = Some([5; 32]);
        assert!(sign_in_or_recover(&url, way).await.is_err(), "{case}");
        relay.lock().unwrap().vault_key = Some(OTHER_KEY);
        assert!(sign_in_or_recover(&url, way).await.is_err(), "{case}");
        sync_accept_device_list(true).unwrap();
        sign_in_or_recover(&url, way).await.expect(&case);
        assert_eq!(saved_key(&url), (key_of(&OTHER_KEY), epoch), "{case}");
        assert_eq!(saved(&url), both(&served), "{case}");
        clear_session().unwrap();
        sign_in_or_recover(&url, way).await.expect("asked once");
        clear_session().unwrap();
    }
}

/// A key has one epoch. A list signed with the saved key that names another one is refused, on
/// a signed-in device too, and there is no prompt that accepts it.
#[tokio::test]
async fn the_same_key_with_another_epoch_is_refused() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    let sentence = saved_list::ListRefused::OtherEpoch.sentence();
    let (url, relay) = serve(Relay {
        list: Some(SignedRoster {
            vault_key_epoch: 1,
            ..list(9, &[1, 2])
        }),
        devices: vec![(3, "pending")],
        ..Default::default()
    });
    start_clean(&url);
    signed_in(&url, &known);
    for command in ["approve", "remove", "read"] {
        let refused = match command {
            "approve" => sync_approve_device(device_fingerprint(3)).await.err(),
            "remove" => sync_remove_device(device_fingerprint(2), PASSWORD.into())
                .await
                .err(),
            _ => device_notices::read_list().await.err(),
        };
        assert_eq!(refused.as_deref(), Some(sentence), "{command}");
        assert!(relay.lock().unwrap().uploaded.is_empty(), "{command}");
        assert_eq!(saved(&url), both(&known), "{command}");
    }
    clear_session().unwrap();
    for way in ["sign in", "recover"] {
        let refused = sign_in_or_recover(&url, way).await.err();
        assert_eq!(refused.as_deref(), Some(sentence), "{way}");
        assert!(load_session_from_store().unwrap().is_none(), "{way}");
        assert!(sync_refused_device_list().is_none(), "{way}");
    }
    // The honest list is taken afterwards.
    relay.lock().unwrap().list = Some(list(9, &[1, 2]));
    sign_in(&url).await.unwrap();
    clear_session().unwrap();
}

/// An anchor saved by an earlier version has no key. A signed-in install completes it at start,
/// from its session. A signed-out one takes the first key it accepts.
#[tokio::test]
async fn an_anchor_from_an_earlier_version_gets_its_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    for signed_in_at_start in [true, false] {
        let (url, relay) = serve(Relay {
            list: Some(list(9, &[1, 2])),
            vault_key: Some(OTHER_KEY),
            ..Default::default()
        });
        start_clean(&url);
        let mut s = session(&url, EMAIL, &known);
        s.epoch = 2;
        store_session(&s).unwrap();
        let mut earlier = anchor(77, SALT, &known);
        earlier.epoch = 1;
        let json = serde_json::to_string(&earlier).unwrap();
        assert!(!json.contains("list_key"));
        let other_account = anchor(88, SALT, &known);
        let other_spelling = earlier_name(&url.replace("127.0.0.1", "127.0.0.1."), EMAIL);
        store_under(&saved_list::anchor_account_name(&url, EMAIL), &earlier);
        store_under(&other_spelling, &other_account);
        if signed_in_at_start {
            start_again();
            assert_eq!(saved_key(&url), (key_of(&KEY), 2));
            let other = store_get(&other_spelling).unwrap();
            assert!(!other.unwrap().contains("list_key"), "of another account");
        }
        clear_session().unwrap();
        start_again();
        let result = sign_in(&url).await;
        if signed_in_at_start {
            assert_eq!(
                result.err().as_deref(),
                Some(saved_list::ListRefused::OtherKey.sentence())
            );
        } else {
            result.unwrap();
            assert_eq!(saved_key(&url), (key_of(&OTHER_KEY), 0));
        }
        drop(relay);
        clear_session().unwrap();
        saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    }
}

/// Where an ordinary account meets the key check. A relay restored from a backup has the same
/// key: the prompt is the one it always was, without the separate confirmation. A relay set up
/// again has another account with another key, which the relay could also pretend: it is asked
/// about once, or not at all after "Forget this account". Another email has its own anchor and
/// is never asked about.
#[tokio::test]
async fn the_key_check_leaves_ordinary_accounts_alone() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(4, &[1, 2])),
        ..Default::default()
    });
    start_clean(&url);
    signed_in(&url, &list(7, &[1, 2]));
    clear_session().unwrap();
    let refused = sign_in(&url).await.err().expect("restored");
    assert_eq!(refused, saved_list::ListRefused::Older.sentence());
    assert!(!sync_refused_device_list().unwrap().other_key);
    sync_accept_device_list(false).unwrap();
    sign_in(&url).await.unwrap();

    // Another account on this computer, while the first one is still signed in.
    let second = "second@example.test";
    saved_list::clear_account_anchor(&url, second).unwrap();
    {
        let mut relay = relay.lock().unwrap();
        relay.vault_key = Some(OTHER_KEY);
        relay.tenant = Some(88);
        relay.list = Some(SignedRoster {
            tenant_id: Uuid::from_u128(88),
            ..list(2, &[1])
        });
    }
    sign_in_as(&url, second).await.unwrap();
    assert_eq!(saved_key(&url), (key_of(&KEY), 0), "the first one's");

    clear_session().unwrap();
    saved_list::clear_account_anchor(&url, second).unwrap();
    let code = data_encoding::BASE32_NOPAD.encode(&RECOVERY);
    sync_recover(url.clone(), second.into(), code)
        .await
        .unwrap();

    // The relay was set up again: the same address and email, another account. The salt check
    // stops a password first; a recovery code gets as far as the list.
    clear_session().unwrap();
    let refused = recover(&url).await.err().expect("asked");
    assert_eq!(refused, saved_list::ListRefused::OtherKey.sentence());
    let shown = sync_refused_device_list().unwrap();
    assert!(shown.other_key && !shown.brings_back_removed);
    assert!(shown.saved_members_known);
    assert_eq!(shown.missing, ["Device 2"]);
    sync_accept_device_list(true).unwrap();
    recover(&url).await.unwrap();
    assert_eq!(saved_key(&url), (key_of(&OTHER_KEY), 0));
    let s = load_session_from_store().unwrap().unwrap();
    assert!(
        recovery_code::has_just_joined(&s),
        "the new account's code is no news"
    );
    for way in ["sign in", "recover"] {
        clear_session().unwrap();
        sign_in_or_recover(&url, way).await.expect("asked once");
    }

    // Set up again once more, and the person forgets the account first.
    clear_session().unwrap();
    sync_forget_account(url.clone(), EMAIL.into()).unwrap();
    {
        let mut relay = relay.lock().unwrap();
        relay.vault_key = Some([5; 32]);
        relay.salt = Some([8; 16]);
        relay.tenant = Some(99);
        relay.list = Some(SignedRoster {
            tenant_id: Uuid::from_u128(99),
            ..list(1, &[1])
        });
    }
    for way in ["sign in", "recover"] {
        sign_in_or_recover(&url, way).await.expect("forgotten");
        clear_session().unwrap();
    }
}

/// The relay names the tenant, so it can't get around the key check by naming another one,
/// with the salt this device knows and a newer list.
#[tokio::test]
async fn naming_another_account_does_not_hide_another_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for way in ["sign in", "recover"] {
        let (url, _relay) = serve(Relay {
            list: Some(SignedRoster {
                tenant_id: Uuid::from_u128(99),
                ..list(9, &[1, 2])
            }),
            tenant: Some(99),
            vault_key: Some(OTHER_KEY),
            ..Default::default()
        });
        start_clean(&url);
        signed_in(&url, &list(7, &[1, 2]));
        clear_session().unwrap();
        let refused = sign_in_or_recover(&url, way).await.err();
        assert_eq!(
            refused.as_deref(),
            Some(saved_list::ListRefused::OtherKey.sentence()),
            "{way}"
        );
        assert!(sync_refused_device_list().unwrap().other_key, "{way}");
        assert!(load_session_from_store().unwrap().is_none(), "{way}");
        assert_eq!(saved_key(&url), (key_of(&KEY), 0), "{way}");
    }
}

/// If the anchor couldn't be completed at start, a sign-in over the live session is compared
/// with that session's own key, unless the person has forgotten the account.
#[tokio::test]
async fn a_live_session_stands_in_for_an_anchor_without_a_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    for tenant in [77, 99] {
        let (url, _relay) = serve(Relay {
            list: Some(SignedRoster {
                tenant_id: Uuid::from_u128(tenant),
                ..list(9, &[1, 2])
            }),
            tenant: Some(tenant),
            vault_key: Some(OTHER_KEY),
            ..Default::default()
        });
        start_clean(&url);
        store_session(&session(&url, EMAIL, &known)).unwrap();
        let name = saved_list::anchor_account_name(&url, EMAIL);
        store_under(&name, &anchor(77, SALT, &known));
        let refused = recover(&url).await.err();
        assert_eq!(
            refused.as_deref(),
            Some(saved_list::ListRefused::OtherKey.sentence()),
            "tenant {tenant}"
        );
        if tenant == 99 {
            sync_forget_account(url.clone(), EMAIL.into()).unwrap();
            recover(&url).await.unwrap();
        }
        clear_session().unwrap();
    }
}

/// The app is killed between saving the session and saving the anchor. Whatever was being
/// saved, the next start works with it, and signing out and in again is never a dead end.
#[tokio::test]
async fn a_stop_between_the_session_and_the_anchor_leaves_a_working_account() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    let served_now = list(9, &[1, 2]);
    for case in ["first sign-in", "a newer list", "another key accepted"] {
        let vault_key = if case == "another key accepted" {
            OTHER_KEY
        } else {
            KEY
        };
        let (url, _relay) = serve(Relay {
            list: Some(served_now.clone()),
            devices: vec![(3, "pending")],
            vault_key: Some(vault_key),
            ..Default::default()
        });
        start_clean(&url);
        if case != "first sign-in" {
            signed_in(&url, &known);
        }
        // Only the session was saved.
        let mut s = session(&url, EMAIL, &served_now);
        s.vault_key_b64 = B64.encode(vault_key);
        store_session(&s).unwrap();

        // The next start.
        start_again();
        sync_approve_device(device_fingerprint(3))
            .await
            .expect(case);
        assert_eq!(saved_key(&url), (key_of(&vault_key), 0), "{case}");
        clear_session().unwrap();
        sign_in(&url).await.expect(case);

        // The same stop, then a sign-out before anything else was saved.
        clear_session().unwrap();
        saved_list::clear_account_anchor(&url, EMAIL).unwrap();
        if case != "first sign-in" {
            signed_in(&url, &known);
        }
        store_session(&s).unwrap();
        clear_session().unwrap();
        if case == "another key accepted" {
            assert!(sign_in(&url).await.is_err(), "asked again");
            sync_accept_device_list(true).unwrap();
        }
        sign_in(&url).await.expect(case);
        clear_session().unwrap();
    }
}

// ----- Declining, a declined device, signing out, and the added-device notice -----

/// Signed in on device 1 with `saved` as its list, its own key known.
fn signed_in_as_one(url: &str, saved: &SignedRoster) -> Session {
    let mut s = session(url, EMAIL, saved);
    s.device_fingerprint = Some(device_fingerprint(1));
    s.refresh_token = Some("r".into());
    store_session(&s).unwrap();
    saved_list::store_anchor(&s, Some(saved)).unwrap();
    s
}

fn start_clean(url: &str) {
    saved_list::clear_account_anchor(url, EMAIL).unwrap();
    device_notices::clear_refusals(url, EMAIL).unwrap();
    let s = session(url, EMAIL, &list(0, &[]));
    for fp in device_notices::added_devices(&s).unwrap() {
        store_session(&s).unwrap();
        device_notices::dismiss_added(&fp.fingerprint).unwrap();
    }
    device_notices::forget_relay_routes();
}

fn listed(status: &SyncStatusDto, id: u128) -> Option<&DeviceRosterEntryDto> {
    status
        .roster
        .iter()
        .find(|d| d.fingerprint == device_fingerprint(id))
}

/// Decline is offered for a waiting device only when the relay has it and the device isn't on
/// the list this install saved.
#[tokio::test]
async fn decline_is_offered_only_where_it_works() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2])),
        devices: vec![(1, "active"), (2, "pending"), (3, "pending")],
        declines: true,
        ..Default::default()
    });
    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[1, 2]));

    let status = sync_status().await.unwrap();
    let three = listed(&status, 3).unwrap();
    assert!(three.can_decline);
    assert_eq!(three.request_id, Some(request_of(3).to_string()));
    assert!(
        !listed(&status, 2).unwrap().can_decline,
        "on the saved list"
    );
    assert!(!listed(&status, 1).unwrap().can_decline, "not waiting");

    relay.lock().unwrap().declines = false;
    device_notices::forget_relay_routes();
    let status = sync_status().await.unwrap();
    assert!(!listed(&status, 3).unwrap().can_decline, "an older relay");

    // What one relay offers says nothing about another.
    relay.lock().unwrap().declines = true;
    device_notices::forget_relay_routes();
    let (older, _relay) = serve(Relay::default());
    assert!(device_notices::relay_offers_decline(&url).await);
    assert!(!device_notices::relay_offers_decline(&older).await);
    assert!(device_notices::relay_offers_decline(&url).await);
    clear_session().unwrap();
}

/// A decline names the request the person saw, and a refusal says why in words.
#[tokio::test]
async fn decline_names_the_request_and_says_why_it_was_refused() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2])),
        devices: vec![(1, "active"), (2, "pending"), (3, "pending")],
        declines: true,
        ..Default::default()
    });
    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[1, 2]));

    let refused = [
        (
            "request_changed",
            "It asked again since you looked. Check the list again.",
        ),
        (
            "already_approved",
            "It was already approved on another device.",
        ),
        (
            "recovering",
            "It signed in with the recovery code, so it can't be declined.",
        ),
    ];
    for (code, said) in refused {
        relay.lock().unwrap().decline_refused = Some(code);
        let error = sync_decline_device(device_fingerprint(3), request_of(3).to_string())
            .await
            .err()
            .expect(code);
        assert_eq!(error, said);
    }
    relay.lock().unwrap().decline_refused = Some("device_declined");
    assert!(
        sync_decline_device(device_fingerprint(3), request_of(3).to_string())
            .await
            .is_ok(),
        "declined already"
    );

    relay.lock().unwrap().decline_refused = None;
    relay.lock().unwrap().decline_calls.clear();
    let status = sync_decline_device(device_fingerprint(3), request_of(3).to_string())
        .await
        .unwrap();
    assert_eq!(
        relay.lock().unwrap().decline_calls,
        [(Uuid::from_u128(3), request_of(3))]
    );
    assert!(listed(&status, 3).is_none(), "the request is gone");

    // Device 2 is on the saved list: it isn't declined, whatever the page sent.
    relay.lock().unwrap().decline_calls.clear();
    let error = sync_decline_device(device_fingerprint(2), request_of(2).to_string())
        .await
        .err()
        .unwrap();
    assert!(error.contains("Remove it instead"), "{error}");
    assert!(relay.lock().unwrap().decline_calls.is_empty());
    clear_session().unwrap();
}

/// An access token that ran out just before a decline is renewed, and the same decline is sent once
/// more.
#[tokio::test]
async fn a_decline_with_a_token_that_ran_out_is_sent_once_more() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2])),
        devices: vec![(1, "active"), (2, "active"), (3, "pending")],
        declines: true,
        ..Default::default()
    });
    let decline = || sync_decline_device(device_fingerprint(3), request_of(3).to_string());
    let sent = (Uuid::from_u128(3), request_of(3));

    // The relay refuses the renewal, and then the new token too.
    for (refresh_refused, calls) in [(Some("unauthorized"), 1), (None, 2)] {
        start_clean(&url);
        signed_in_as_one(&url, &list(5, &[1, 2]));
        {
            let mut relay = relay.lock().unwrap();
            relay.decline_bearer = Some("none counts");
            relay.refresh_refused = refresh_refused;
            relay.decline_calls.clear();
            relay.renewed_with.clear();
        }
        assert!(decline().await.is_err());
        let relay = relay.lock().unwrap();
        assert_eq!(relay.decline_calls, vec![sent; calls]);
        assert_eq!(relay.renewed_with, ["r"]);
        assert!(relay.declined.is_empty());
    }

    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[1, 2]));
    {
        let mut relay = relay.lock().unwrap();
        relay.decline_bearer = Some("a2");
        relay.decline_calls.clear();
        relay.renewed_with.clear();
    }
    let status = decline().await.unwrap();
    assert!(listed(&status, 3).is_none(), "the request is gone");
    assert_eq!(relay.lock().unwrap().decline_calls, [sent, sent]);
    assert_eq!(relay.lock().unwrap().renewed_with, ["r"]);
    clear_session().unwrap();
}

/// Another device approved the request after the person looked: nothing is sent.
#[tokio::test]
async fn a_device_that_was_approved_meanwhile_is_not_declined() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(6, &[1, 2, 3])),
        devices: vec![(1, "active"), (2, "active"), (3, "active")],
        declines: true,
        ..Default::default()
    });
    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[1, 2]));
    let error = sync_decline_device(device_fingerprint(3), request_of(3).to_string())
        .await
        .err()
        .unwrap();
    assert_eq!(error, "It was already approved on another device.");
    assert!(relay.lock().unwrap().decline_calls.is_empty());
    clear_session().unwrap();
}

/// This device's request was declined: it says so, unless its own key is on the saved list,
/// where the relay's answer is wrong. A removal is still a removal.
#[tokio::test]
async fn a_declined_device_is_told_unless_its_key_is_on_the_list() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[2])),
        devices: vec![(1, "pending"), (2, "active")],
        declined: vec![1],
        ..Default::default()
    });
    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[2]));
    let status = sync_status().await.unwrap();
    assert!(status.declined && !status.removed);

    signed_in_as_one(&url, &list(5, &[1, 2]));
    let status = sync_status().await.unwrap();
    assert!(!status.declined, "its own key is on the list");

    relay.lock().unwrap().declined.clear();
    relay.lock().unwrap().devices = vec![(1, "revoked"), (2, "active")];
    let status = sync_status().await.unwrap();
    assert!(status.removed && !status.declined);
    clear_session().unwrap();
}

/// A device that slept through the decline learns it from the refused renewal, and keeps
/// knowing it until it signs in again.
#[tokio::test]
async fn a_refused_renewal_says_declined_until_the_next_sign_in() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[2])),
        refresh_refused: Some("unauthorized"),
        ..Default::default()
    });
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(5, &[2]));
    assert!(refresh_access_token().await.is_err());
    assert!(
        !device_notices::was_declined(&s).unwrap(),
        "another refusal"
    );

    relay.lock().unwrap().refresh_refused = Some("device_declined");
    signed_in_as_one(&url, &list(5, &[1, 2]));
    assert!(refresh_access_token().await.is_err());
    assert!(
        !device_notices::was_declined(&s).unwrap(),
        "its key is on the list"
    );

    let s = signed_in_as_one(&url, &list(5, &[2]));
    assert!(refresh_access_token().await.is_err());
    assert!(device_notices::was_declined(&s).unwrap());

    clear_session().unwrap();
    relay.lock().unwrap().list = Some(list(6, &[2]));
    sign_in(&url).await.unwrap();
    assert!(!device_notices::was_declined(&s).unwrap(), "a new request");
    clear_session().unwrap();
}

/// A removed device whose sign-in can't be renewed when the app starts is told it was removed,
/// also after its spent sign-in is gone, until it signs in again.
#[tokio::test]
async fn a_removed_device_says_so_after_a_restart_with_an_expired_sign_in() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[2])),
        refresh_refused: Some("device_removed"),
        devices_expired: true,
        ..Default::default()
    });
    start_clean(&url);
    REMOVED.reset();
    let s = signed_in_as_one(&url, &list(5, &[2]));
    let status = sync_status().await.unwrap();
    assert!(status.removed, "{} {:?}", status.phase, status.last_error);
    assert_ne!(status.phase, "auth_expired");
    assert_eq!(status.last_error, None);
    assert!(device_notices::was_removed(&s).unwrap());

    // Started again, with the spent sign-in gone.
    REMOVED.reset();
    store_session(&invalidate_session_credentials(
        load_session().unwrap().unwrap(),
    ))
    .unwrap();
    let status = sync_status().await.unwrap();
    assert!(
        status.removed && status.last_error.is_none(),
        "{} {:?}",
        status.phase,
        status.last_error
    );

    // Signing in again asks to join again.
    clear_session().unwrap();
    {
        let mut r = relay.lock().unwrap();
        r.refresh_refused = None;
        r.devices_expired = false;
        r.devices = vec![(1, "pending"), (2, "active")];
        r.list = Some(list(6, &[2]));
    }
    let status = sign_in(&url).await.unwrap();
    assert!(!status.removed, "{} {:?}", status.phase, status.last_error);
    assert!(!device_notices::was_removed(&s).unwrap(), "a new request");
    clear_session().unwrap();
    REMOVED.reset();
}

/// A device that slept past its access token while another device removed it learns that from
/// the refused renewal when it wakes, and says so rather than "sign in again".
#[tokio::test]
async fn a_renewal_refused_after_removal_while_asleep_says_removed() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[2])),
        refresh_refused: Some("device_removed"),
        devices_expired: true,
        ..Default::default()
    });
    start_clean(&url);
    reset_published_lane_state(None);
    let mut s = signed_in_as_one(&url, &list(5, &[2]));
    s.sync_enabled = true;
    store_session(&s).unwrap();
    // What the drain does on waking: renew, and stop when the relay refuses.
    assert!(matches!(
        refresh_access_token().await,
        Err(RefreshFailure::Rejected(_))
    ));
    expire_session_terminally();
    let status = sync_status().await.unwrap();
    assert!(status.removed, "{} {:?}", status.phase, status.last_error);
    assert_ne!(status.phase, "auth_expired");
    assert_eq!(status.last_error, None);

    // A list that names this device as still on the account outweighs it.
    {
        let mut r = relay.lock().unwrap();
        r.devices_expired = false;
        r.devices = vec![(1, "active"), (2, "active")];
    }
    store_session(&s).unwrap();
    reset_published_lane_state(None);
    let status = sync_status().await.unwrap();
    assert!(!status.removed, "{} {:?}", status.phase, status.last_error);
    assert!(!device_notices::was_removed(&s).unwrap());
    clear_session().unwrap();
}

/// A relay that refuses a removed device's renewal without saying why: the held drain ends,
/// and the device still says it was removed, also after a restart.
#[tokio::test]
async fn a_held_drain_that_cannot_renew_remembers_the_removal() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[2])),
        devices: vec![(1, "revoked"), (2, "active")],
        refresh_refused: Some("unauthorized"),
        ..Default::default()
    });
    start_clean(&url);
    reset_published_lane_state(None);
    let mut s = signed_in_as_one(&url, &list(5, &[2]));
    s.sync_enabled = true;
    store_session(&s).unwrap();
    assert!(check_if_removed().await.unwrap(), "the list says removed");

    // The access token runs out while the drain holds.
    relay.lock().unwrap().devices_expired = true;
    let stop = AtomicBool::new(false);
    assert!(hold_drain_or_end_while_removed(&stop).await.is_err());
    assert!(device_notices::was_removed(&s).unwrap());
    assert!(load_session().unwrap().unwrap().refresh_token.is_none());
    let status = sync_status().await.unwrap();
    assert!(status.removed, "{} {:?}", status.phase, status.last_error);
    assert_eq!(status.last_error, None);

    // Started again.
    reset_published_lane_state(None);
    let status = sync_status().await.unwrap();
    assert!(status.removed, "{} {:?}", status.phase, status.last_error);
    assert_ne!(status.phase, "auth_expired");
    clear_session().unwrap();
    reset_published_lane_state(None);
}

/// A sign-in that ran out for any other reason still says to sign in again, sync on or off.
#[tokio::test]
async fn an_ordinary_expiry_still_says_sign_in_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(Relay {
        list: Some(list(5, &[2])),
        refresh_refused: Some("unauthorized"),
        devices_expired: true,
        ..Default::default()
    });
    start_clean(&url);
    REMOVED.reset();
    reset_published_lane_state(None);
    let mut s = signed_in_as_one(&url, &list(5, &[2]));
    let status = sync_status().await.unwrap();
    assert!(
        !status.removed && !status.declined,
        "{} {:?}",
        status.phase,
        status.last_error
    );
    assert_eq!(status.phase, "auth_expired");
    assert_eq!(status.last_error.as_deref(), Some(SIGN_IN_EXPIRED));

    s.sync_enabled = true;
    store_session(&s).unwrap();
    assert!(refresh_access_token().await.is_err());
    expire_session_terminally();
    let status = sync_status().await.unwrap();
    assert!(!status.removed, "{} {:?}", status.phase, status.last_error);
    assert_eq!(status.phase, "auth_expired");
    assert!(!device_notices::was_removed(&s).unwrap());
    reset_published_lane_state(None);
    clear_session().unwrap();
}

/// An access token that runs out `minutes` after `now`.
fn access_token(now: chrono::DateTime<chrono::Utc>, minutes: i64) -> String {
    let exp = now.timestamp() + minutes * 60;
    let claims = serde_json::json!({ "exp": exp }).to_string();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("h.{}.s", b64.encode(claims))
}

/// The reply to a renewal is lost, and the device sleeps. When it asks again it gets the same
/// answer, whose access token has run out by then, and renews once more.
#[tokio::test]
async fn a_lost_renewal_is_asked_for_again_and_renewed_at_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let now = chrono::Utc::now();
    let (slept, fresh) = (access_token(now, -9 * 60), access_token(now, 15));
    let (url, relay) = serve(Relay {
        renewals: vec![None, Some((slept, "r2")), Some((fresh.clone(), "r3"))],
        date: Some(now.to_rfc2822()),
        ..Default::default()
    });
    start_clean(&url);
    let mut s = signed_in_as_one(&url, &list(5, &[1]));
    s.refresh_token = Some("r1".into());
    store_session(&s).unwrap();

    let lost = refresh_access_token().await;
    assert!(matches!(
        lost,
        Err(RefreshFailure::Network(_) | RefreshFailure::Transient(_))
    ));
    assert_eq!(refresh_access_token().await.unwrap(), fresh);
    assert_eq!(relay.lock().unwrap().renewed_with, ["r1", "r1", "r2"]);
    let saved = load_session().unwrap().unwrap();
    assert_eq!(saved.bearer, fresh);
    assert_eq!(saved.refresh_token.as_deref(), Some("r3"));
    clear_session().unwrap();
}

/// This computer's clock doesn't decide whether a token has run out, in either direction, and
/// a relay whose tokens always look expired is asked twice, not for ever.
#[tokio::test]
async fn a_wrong_clock_never_makes_renewals_loop() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let now = chrono::Utc::now();
    let day = chrono::Duration::days(1);
    for (relay_time, minutes, asked) in [
        (now - day, 15, 1),
        (now + day, 15, 1),
        (now + day, -60, 2),
        (now, -60, 2),
    ] {
        let answer = || Some((access_token(relay_time, minutes), "r2"));
        let (url, relay) = serve(Relay {
            renewals: vec![answer(), answer(), answer()],
            date: Some(relay_time.to_rfc2822()),
            ..Default::default()
        });
        start_clean(&url);
        let mut s = signed_in_as_one(&url, &list(5, &[1]));
        s.refresh_token = Some("r1".into());
        store_session(&s).unwrap();
        refresh_access_token().await.unwrap();
        assert_eq!(relay.lock().unwrap().renewed_with.len(), asked);
    }
    clear_session().unwrap();
}

/// Signing out ends the sign-in at the relay, and never waits for it.
#[tokio::test]
async fn signing_out_ends_the_sign_in_at_the_relay() {
    let (url, relay) = serve(Relay::default());
    let mut s = session(&url, EMAIL, &list(0, &[]));
    s.refresh_token = Some("the token".into());
    device_notices::sign_out_at_relay(&s);
    for _ in 0..100 {
        if !relay.lock().unwrap().signed_out.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(relay.lock().unwrap().signed_out, ["the token"]);

    // A relay that never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    s.server_url = format!("http://{}", silent.local_addr().unwrap());
    let started = Instant::now();
    device_notices::sign_out_at_relay(&s);
    assert!(started.elapsed() < Duration::from_millis(500));
}

/// A device added elsewhere is noticed once, until dismissed. Nothing is shown on a first read,
/// for a device this one approved, or for this device itself.
#[tokio::test]
async fn a_device_added_elsewhere_is_noticed_once() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(6, &[1, 2, 3])),
        ..Default::default()
    });
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(5, &[1, 2]));
    device_notices::read_list().await.unwrap();
    device_notices::read_list().await.unwrap();
    let added = device_notices::added_devices(&s).unwrap();
    let names: Vec<_> = added.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Device 3"]);
    assert_eq!(sync_status().await.unwrap().added_devices, added);
    sync_dismiss_added_device(device_fingerprint(3)).unwrap();
    assert!(device_notices::added_devices(&s).unwrap().is_empty());

    // An anchor from before devices were saved: the first read only saves them.
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(5, &[1]));
    store_under(
        &saved_list::anchor_account_name(&url, EMAIL),
        &anchor(77, SALT, &list(5, &[1])),
    );
    device_notices::read_list().await.unwrap();
    assert!(device_notices::added_devices(&s).unwrap().is_empty());

    // This device approves device 4 itself.
    relay.lock().unwrap().devices =
        vec![(1, "active"), (2, "active"), (3, "active"), (4, "pending")];
    sync_approve_device(device_fingerprint(4)).await.unwrap();
    device_notices::read_list().await.unwrap();
    assert!(device_notices::added_devices(&s).unwrap().is_empty());

    // This device on a list that didn't have it.
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(6, &[2]));
    relay.lock().unwrap().list = Some(list(7, &[1, 2]));
    device_notices::read_list().await.unwrap();
    assert!(device_notices::added_devices(&s).unwrap().is_empty());
    clear_session().unwrap();
}

/// Taking a refused list to sign in is a new request too.
#[tokio::test]
async fn signing_in_with_a_refused_list_is_a_new_request() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(Relay {
        list: Some(list(4, &[2])),
        ..Default::default()
    });
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(5, &[2]));
    device_notices::mark_declined(&s).unwrap();
    clear_session().unwrap();
    assert!(sign_in(&url).await.is_err(), "older than the saved list");
    assert!(device_notices::was_declined(&s).unwrap());
    sync_accept_device_list(false).unwrap();
    sign_in(&url).await.unwrap();
    assert!(!device_notices::was_declined(&s).unwrap());
    clear_session().unwrap();
}

/// Approving a request that was declined meanwhile says so in words, and isn't retried.
#[tokio::test]
async fn approving_a_declined_request_says_so() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1])),
        devices: vec![(1, "active"), (3, "pending")],
        uploads: vec![Upload::Refused("device_declined")],
        ..Default::default()
    });
    start_clean(&url);
    signed_in_as_one(&url, &list(5, &[1]));
    let error = sync_approve_device(device_fingerprint(3))
        .await
        .err()
        .unwrap();
    assert_eq!(error, device_notices::DECLINED_ON_ANOTHER_DEVICE);
    assert_eq!(relay.lock().unwrap().uploaded.len(), 1, "not retried");
    clear_session().unwrap();
}

/// A device added while this one was signed out is noticed at the next sign-in, as after a
/// password change on another device. A first sign-in on this install shows nothing.
#[tokio::test]
async fn a_device_added_while_signed_out_is_noticed_at_sign_in() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(Relay {
        list: Some(list(5, &[1, 2])),
        ..Default::default()
    });
    start_clean(&url);
    clear_session().unwrap();
    sign_in(&url).await.unwrap();
    let s = load_session().unwrap().unwrap();
    assert!(
        device_notices::added_devices(&s).unwrap().is_empty(),
        "first sign-in"
    );
    device_notices::read_list().await.unwrap();

    clear_session().unwrap();
    relay.lock().unwrap().list = Some(list(6, &[1, 2, 3]));
    sign_in(&url).await.unwrap();
    let s = load_session().unwrap().unwrap();
    let names: Vec<_> = device_notices::added_devices(&s)
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["Device 3"]);
    clear_session().unwrap();
}

/// Forgetting the account forgets that it was declined and what it noticed.
#[tokio::test]
async fn forgetting_the_account_forgets_its_notices() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(Relay {
        list: Some(list(6, &[1, 2, 3])),
        ..Default::default()
    });
    start_clean(&url);
    let s = signed_in_as_one(&url, &list(5, &[1, 2]));
    device_notices::read_list().await.unwrap();
    device_notices::mark_declined(&s).unwrap();
    assert!(!device_notices::added_devices(&s).unwrap().is_empty());
    saved_list::forget_account_anchor(&url, EMAIL).unwrap();
    assert!(device_notices::added_devices(&s).unwrap().is_empty());
    assert!(!device_notices::was_declined(&s).unwrap());
    clear_session().unwrap();
}

const NEW: &str = "a new battery staple";

/// Signed in with a refresh token, against `relay`, where `PASSWORD` counts.
fn before_a_change(relay: Relay) -> Arc<Mutex<Relay>> {
    let (url, relay) = serve(Relay {
        password: Some(password(PASSWORD)),
        ..relay
    });
    let session = Session {
        refresh_token: Some("r1".into()),
        ..session(&url, EMAIL, &list(7, &[1, 2]))
    };
    store_session(&session).unwrap();
    relay
}

async fn change(current: Option<&str>) -> Result<(), String> {
    in_time(sync_change_password(
        current.map(str::to_string),
        NEW.into(),
    ))
    .await
}

/// `password` counts, and opens the wrapped key stored with it.
fn assert_counts(relay: &Arc<Mutex<Relay>>, which: &str, case: &str) {
    let (auth_key, wrap) = relay.lock().unwrap().password.clone().unwrap();
    let (auth, master) = keys_of(which);
    assert_eq!(auth_key, auth, "{case}");
    let wrap = B64.decode(wrap).unwrap();
    let key = unwrap_vault_key(&master, &wrap, WRAP_VAULT_PW_DOMAIN).unwrap();
    assert_eq!(key, KEY, "{case}");
}

/// The request or its reply is lost, in every order: the change still succeeds, what is stored
/// fits together, and nothing but the new password and one wrapped key is ever sent.
#[tokio::test]
async fn a_password_change_without_a_reply_still_succeeds() {
    use Change::*;
    let _slot = tests::SESSION_SLOT.lock().await;
    for current in [Some(PASSWORD), None] {
        for (case, changes, sent) in [
            ("nothing lost", vec![], 1),
            ("reply lost", vec![ReplyLost], 3),
            ("behind a proxy", vec![ReplyLostBehindProxy], 3),
            ("a silent connection", vec![Silent], 3),
            ("request lost", vec![NeverArrives], 2),
            ("the first one late", vec![Late], 2),
        ] {
            let relay = before_a_change(Relay {
                waiver: current.is_none(),
                changes,
                ..Default::default()
            });
            let result = change(current).await;
            assert_eq!(result, Ok(()), "{case}");
            assert_counts(&relay, NEW, case);
            let relay = relay.lock().unwrap();
            assert_eq!(relay.changed_with.len(), sent, "{case}");
            let first = &relay.changed_with[0];
            for (n, (bearer, with, new, wrap)) in relay.changed_with.iter().enumerate() {
                assert_eq!(bearer, "a2", "{case}: the renewed access token");
                assert_eq!((new, wrap), (&first.2, &first.3), "{case}");
                let current = if n == 2 {
                    Some(&first.2)
                } else {
                    first.1.as_ref()
                };
                assert_eq!(with.as_ref(), current, "{case}");
            }
        }
    }
    clear_session().unwrap();
}

/// Without a connection it says so, whatever was stored, and the same entries work later.
#[tokio::test]
async fn a_password_change_can_be_repeated_later() {
    use Change::*;
    let _slot = tests::SESSION_SLOT.lock().await;
    for current in [Some(PASSWORD), None] {
        for (case, changes, sent) in [
            ("both requests lost", vec![NeverArrives, NeverArrives], 2),
            ("silent twice", vec![Silent, Silent], 2),
            ("both replies lost", vec![ReplyLost, ReplyLost], 2),
            (
                "the check lost",
                vec![ReplyLost, Refused("401 Unauthorized"), NeverArrives],
                3,
            ),
        ] {
            let relay = before_a_change(Relay {
                waiver: current.is_none(),
                changes,
                ..Default::default()
            });
            assert_eq!(
                change(current).await,
                Err(UNREACHABLE.to_string()),
                "{case}"
            );
            assert_eq!(relay.lock().unwrap().changed_with.len(), sent, "{case}");
            assert_eq!(change(current).await, Ok(()), "{case}");
            assert_counts(&relay, NEW, case);
        }
    }
    // The sign-in can't be renewed: no password is sent.
    let relay = before_a_change(Relay {
        renewals: vec![None],
        ..Default::default()
    });
    assert_eq!(change(Some(PASSWORD)).await, Err(UNREACHABLE.to_string()));
    assert!(relay.lock().unwrap().changed_with.is_empty());
    relay.lock().unwrap().refresh_refused = Some("unauthorized");
    assert_eq!(
        change(Some(PASSWORD)).await,
        Err(SIGN_IN_EXPIRED.to_string())
    );
    assert!(relay.lock().unwrap().changed_with.is_empty());
    clear_session().unwrap();
}

/// The sign-in runs out or ends while a change waits for a reply. The right password is never
/// called wrong for that, and there are still at most three requests.
#[tokio::test]
async fn a_sign_in_that_ends_during_a_password_change_is_not_a_wrong_password() {
    use Change::*;
    use Meanwhile::*;
    let _slot = tests::SESSION_SLOT.lock().await;
    let offline = Err(UNREACHABLE.to_string());
    let ended = Err(SIGN_IN_EXPIRED.to_string());
    let clock = TEST_CLOCK_AHEAD.load(Ordering::SeqCst);
    for (changes, said) in [
        (vec![After(Sleeps)], Ok(())),
        (vec![ReplyLostThen(Sleeps)], Ok(())),
        (vec![ReplyLost, After(Sleeps)], Ok(())),
        // The third request can't tell any more whether the first two were about the password.
        (vec![NeverArrives, After(Sleeps)], offline.clone()),
        (vec![After(Sleeps), After(Sleeps)], offline.clone()),
        // Only the third request came too late to tell.
        (
            vec![ReplyLost, Refused("401 Unauthorized"), After(Sleeps)],
            offline.clone(),
        ),
        (vec![After(SleepsOffline)], offline.clone()),
        (vec![ReplyLostThen(SleepsOffline)], offline.clone()),
        (vec![After(Ended)], ended.clone()),
        (vec![ReplyLostThen(Ended)], ended.clone()),
        (vec![ReplyLost, After(Ended)], ended.clone()),
        (vec![After(SignedOut)], ended.clone()),
        (vec![ReplyLostThen(SignedOut)], ended.clone()),
        (vec![NeverArrives, After(SignedOut)], ended.clone()),
        (vec![After(OtherAccount)], ended.clone()),
        (vec![ReplyLostThen(OtherAccount)], ended.clone()),
    ] {
        for current in [Some(PASSWORD), None] {
            let case = format!("{changes:?} {current:?}");
            let now = chrono::Utc::now();
            let token = |n: i64| Some((access_token(now, 15 + n), "r2"));
            let relay = before_a_change(Relay {
                waiver: current.is_none(),
                changes: changes.clone(),
                renewals: (0..6).map(token).collect(),
                tokens_before: 0,
                date: Some(now.to_rfc2822()),
                ..Default::default()
            });
            assert_eq!(change(current).await, said, "{case}");
            let sent = relay.lock().unwrap().changed_with.len();
            assert!(sent <= 3, "{case}: {sent}");
            if said.is_ok() {
                assert_counts(&relay, NEW, &case);
            }
            TEST_CLOCK_AHEAD.store(clock, Ordering::SeqCst);
        }
    }
    // A mistyped password is still wrong after a sleep, if the renewed sign-in says so.
    let now = chrono::Utc::now();
    let _relay = before_a_change(Relay {
        changes: vec![After(Sleeps)],
        renewals: (0..6)
            .map(|n| Some((access_token(now, 15 + n), "r2")))
            .collect(),
        date: Some(now.to_rfc2822()),
        ..Default::default()
    });
    let wrong = Err("The current password is wrong.".to_string());
    assert_eq!(change(Some("not it")).await, wrong);
    TEST_CLOCK_AHEAD.store(clock, Ordering::SeqCst);
    clear_session().unwrap();
}

/// Password storage that can't be read says so, and not that the relay is out of reach. Nothing
/// is sent, and the next click works.
#[tokio::test]
async fn a_password_change_says_when_storage_cannot_be_read() {
    if !tests::alone("a_password_change_says_when_storage_cannot_be_read") {
        return;
    }
    let _slot = tests::SESSION_SLOT.lock().await;
    let relay = before_a_change(Relay::default());
    let click = || storage_gate::before_command("sync_change_password");
    click();
    REFUSE_READS.store(true, Ordering::SeqCst);
    let denied = change(Some(PASSWORD)).await;
    REFUSE_READS.store(false, Ordering::SeqCst);
    let sent = relay.lock().unwrap().changed_with.len();
    click();
    let again = change(Some(PASSWORD)).await;
    clear_session().unwrap();
    assert_eq!(denied, Err(cache::STORAGE_UNREADABLE.to_string()));
    assert_eq!((sent, again), (0, Ok(())));
}

/// A wrong password is still wrong, and only an answer to it says so: a relay that is busy, or
/// whose key changed meanwhile, gives its own reason.
#[tokio::test]
async fn a_refused_password_change_says_why() {
    use Change::*;
    let _slot = tests::SESSION_SLOT.lock().await;
    let wrong = "The current password is wrong.";
    let busy = "429 Too Many Requests";
    let key_changed = "409 Conflict";
    for (case, current, changes, said, sent) in [
        ("mistyped", Some("not it"), vec![], wrong, 0),
        (
            "too long after a recovery",
            None,
            vec![],
            "The 15-minute window",
            2,
        ),
        (
            "busy",
            Some(PASSWORD),
            vec![Refused(busy)],
            "relay error 429",
            1,
        ),
        (
            "busy later",
            Some(PASSWORD),
            vec![NeverArrives, Refused(busy)],
            "relay error 429",
            2,
        ),
        (
            "broken",
            Some(PASSWORD),
            vec![
                Refused("500 Internal Server Error"),
                Refused("503 Service Unavailable"),
            ],
            "relay error 503",
            2,
        ),
        (
            "busy when asked whether it counted",
            Some(PASSWORD),
            vec![Refused("401 Unauthorized"), Refused(busy)],
            "relay error 429",
            2,
        ),
        (
            "the key changed meanwhile",
            Some(PASSWORD),
            vec![NeverArrives, Refused(key_changed)],
            "relay error 409",
            2,
        ),
    ] {
        let relay = before_a_change(Relay {
            changes,
            ..Default::default()
        });
        let error = change(current).await.unwrap_err();
        assert!(error.starts_with(said), "{case}: {error}");
        assert_eq!(relay.lock().unwrap().changed_with.len(), sent, "{case}");
        assert_counts(&relay, PASSWORD, case);
    }
    clear_session().unwrap();
}

/// Before a change the relay is asked for the account's wrap, and nothing is sent until that opens
/// to the key held here (CRYPTO_SPEC §16.6). An ordinary change is as it was.
#[tokio::test]
async fn a_password_change_first_checks_the_accounts_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let busy = Some("503 Service Unavailable");
    let offline = Err(UNREACHABLE.to_string());
    for (case, checks, asked, said) in [
        ("nothing lost", vec![], 1, Ok(())),
        ("one reply lost", vec![None], 2, Ok(())),
        ("busy once", vec![busy], 2, Ok(())),
        ("renewed", vec![Some("401 Unauthorized")], 2, Ok(())),
        // Such a relay can't change an account's key.
        ("an older relay", vec![Some("404 Not Found")], 1, Ok(())),
        ("no reply", vec![None, None], 2, offline.clone()),
        (
            "the sign-in ended",
            vec![Some("401 Unauthorized"); 2],
            2,
            offline,
        ),
        (
            "not approved",
            vec![Some("403 Forbidden")],
            1,
            Err(
                "This device isn't approved yet. Approve it from another device, then change \
                 the password from Settings → Sync."
                    .to_string(),
            ),
        ),
    ] {
        let relay = before_a_change(Relay {
            checks,
            ..Default::default()
        });
        assert_eq!(change(Some(PASSWORD)).await, said, "{case}");
        assert_counts(&relay, if said.is_ok() { NEW } else { PASSWORD }, case);
        let relay = relay.lock().unwrap();
        assert_eq!(relay.checked, asked, "{case}");
        assert_eq!(
            relay.changed_with.len(),
            usize::from(said.is_ok()),
            "{case}"
        );
    }

    // Another key under the same number.
    let relay = before_a_change(Relay::default());
    update_session(|s| s.vault_key_b64 = B64.encode([66u8; 32])).unwrap();
    let said = change(Some(PASSWORD)).await;
    assert_eq!(
        said,
        Err(yapstack_sync_client::saved_list::OTHER_KEY_IN_PLACE.to_string())
    );
    assert_counts(&relay, PASSWORD, "another key");
    assert!(relay.lock().unwrap().changed_with.is_empty());
    clear_session().unwrap();
}

/// Another device sets its own password at the same moment: this one doesn't replace it.
#[tokio::test]
async fn a_password_change_overwrites_no_other() {
    let _slot = tests::SESSION_SLOT.lock().await;
    const OTHER: &str = "from another device";
    for (case, lost) in [
        ("after this one", Change::ThenAnother(OTHER)),
        ("instead of this one", Change::LostToAnother(OTHER)),
    ] {
        let relay = before_a_change(Relay {
            changes: vec![lost],
            ..Default::default()
        });
        assert_eq!(
            change(Some(PASSWORD)).await,
            Err("The current password is wrong.".to_string()),
            "{case}"
        );
        assert_counts(&relay, OTHER, case);
    }
    clear_session().unwrap();
}

/// One Deny when a sign-in starts: it says so, and the next click asks again and works.
#[tokio::test]
async fn a_sign_in_refused_once_can_be_started_again() {
    if !tests::alone("a_sign_in_refused_once_can_be_started_again") {
        return;
    }
    let _slot = tests::SESSION_SLOT.lock().await;
    let known = list(7, &[1, 2]);
    let (url, _relay) = serve(Relay {
        list: Some(known.clone()),
        ..Default::default()
    });
    signed_in(&url, &known);
    let begin = || async {
        let begun = sync_login_begin(url.clone(), EMAIL.into()).await;
        begun.map(|b| b.salt_mismatch)
    };
    let click = || storage_gate::before_command("sync_login_begin");

    click();
    REFUSE_READS.store(true, Ordering::SeqCst);
    let denied = begin().await;
    REFUSE_READS.store(false, Ordering::SeqCst);
    let not_asked = begin().await;
    click();
    let again = begin().await;
    let finished = sync_login_finish(PASSWORD.into()).await;
    clear_session().unwrap();

    let unreadable = Err(cache::STORAGE_UNREADABLE.to_string());
    assert_eq!(denied, unreadable);
    assert_eq!(not_asked, unreadable);
    assert_eq!(again, Ok(false));
    finished.map(|_| ()).unwrap();
}
