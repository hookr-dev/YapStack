//! Pairing between two devices in one process, through a relay that keeps the mailbox and the
//! pairing routes in memory and answers whatever a test tells it to.

use super::pairing::*;
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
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
    /// Stored, and the reply never arrives.
    ReplyLost,
    Code(&'static str),
}

#[derive(Default)]
struct Relay {
    list: Option<(SignedRoster, String)>,
    slots: HashMap<u8, Vec<u8>>,
    open: bool,
    cancelled: bool,
    answers: Vec<Answer>,
    uploads: Vec<serde_json::Value>,
    signed_out: Vec<String>,
    /// Changes what `pair/finish` answers.
    finish_salt: Option<[u8; 16]>,
    /// The relay serves this list at `pair/finish` instead of the one it holds.
    finish_list: Option<SignedRoster>,
    /// The relay serves a newer list at `pair/finish`, with N still on it.
    finish_newer: bool,
    /// `POST /pair/session` is redirected.
    redirect: bool,
    /// Slot whose message is replaced by this many bytes.
    oversized: Option<(u8, usize)>,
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
    fn answer(&mut self, request: &str, body: &[u8]) -> Option<Reply> {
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
        if request.starts_with("GET /sync/info") {
            json(
                200,
                serde_json::json!({ "pairing": 1, "protocol_version": 2 }),
            )
        } else if request.starts_with("POST /elsewhere") {
            self.open = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("POST /pair/session") {
            if self.redirect {
                return Some((308, Vec::new()));
            }
            self.open = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("DELETE /pair/session") {
            self.open = false;
            self.cancelled = true;
            json(200, serde_json::json!({ "status": "ok" }))
        } else if request.starts_with("PUT /pair/message") {
            let slot = slot.unwrap();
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
        } else if request.starts_with("GET /devices/roster") {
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
                Answer::ReplyLost => {
                    self.list = Some((stored, signature));
                    None
                }
                Answer::Changed => {
                    // Another device added device 9 first.
                    let mut other = self.list.as_ref().unwrap().0.clone();
                    other.counter += 1;
                    other.devices.push(entry(9, &[9; 32]));
                    self.list = Some(signed(&other));
                    json(409, serde_json::json!({ "code": "conflict" }))
                }
                Answer::Code(code) => json(409, serde_json::json!({ "code": code })),
            }
        } else if request.starts_with("POST /auth/pair/finish") {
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
                    "tenant_id": Uuid::from_u128(TENANT), "email": EMAIL,
                    "salt_enc": B64.encode(self.finish_salt.unwrap_or(SALT)),
                    "device_list": list, "signature": signature,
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
                if sock.read_line(&mut request).is_err() {
                    return;
                }
                loop {
                    let mut line = String::new();
                    if sock.read_line(&mut line).unwrap_or(0) <= 2 {
                        break;
                    }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                if sock.read_exact(&mut body).is_err() {
                    return;
                }
                let Some((status, bytes)) = shared.lock().unwrap().answer(&request, &body) else {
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
    };
    store_session(&s).unwrap();
    saved_list::clear_account_anchor(url, EMAIL).unwrap();
    saved_list::store_anchor(&s, Some(&list)).unwrap();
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

/// T opens Add device, and N reads its code and runs until it shows the number.
async fn until_number(
    url: &str,
) -> (
    String,
    [u8; 16],
    tokio::task::JoinHandle<Result<Flow, PairStop>>,
) {
    forget_pairings().await;
    let address = pc::RelayAddress::from_saved(url).unwrap();
    let TrustedPairingDto::Showing { code, .. } = start_trusted_at(address).await.unwrap() else {
        panic!("no code")
    };
    let code = pc::PairingCode::parse(&code).unwrap();
    let session_id = *code.session_id();
    begin_new(session_id).await;
    let mailbox = Mailbox::new(url, &session_id, None).unwrap();
    let n = tokio::spawn(async move {
        new_flow(
            code,
            &mailbox,
            Instant::now() + SESSION_LIMIT,
            session_id,
            (Zeroizing::new(N_SEED), Uuid::from_u128(N_ID)),
            "Kitchen\u{202E}PC".into(),
        )
        .await
    });
    let NewPairingDto::Showing { number, .. } =
        wait_new(|s| matches!(s, NewPairingDto::Showing { .. })).await
    else {
        unreachable!()
    };
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    (number, session_id, n)
}

fn checked(session_id: [u8; 16]) -> IdentityChecked {
    IdentityChecked::passed(session_id, public_key(&N_SEED))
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
    assert!(add_device(IdentityChecked::passed(session_id, [7; 32]))
        .await
        .is_err());
    assert!(relay.lock().unwrap().uploads.is_empty());

    let added = add_device(checked(session_id)).await.unwrap();
    assert!(matches!(&added, TrustedPairingDto::Added { name, .. } if name == "KitchenPC"));

    let Ok(Flow::Joined(joined, shown_number, name)) = n.await.unwrap() else {
        panic!("N didn't join")
    };
    assert_eq!((shown_number, name.as_str()), (number.clone(), "KitchenPC"));
    assert_eq!(joined.grant.email, EMAIL);
    assert_eq!(*joined.access_token, "n-access");
    assert!(joined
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
    let canonical = roster_canonical_bytes(&stored).unwrap();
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
    let numbers = paired_numbers(&s);
    assert_eq!(numbers[0].number, number);
    assert_eq!(
        numbers[0].fingerprint,
        sha256_fingerprint(&public_key(&N_SEED))
    );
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
    assert!(matches!(n.await.unwrap(), Ok(Flow::Joined(..))));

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
    let (url, relay) = serve(relay_with_list());
    relay.lock().unwrap().answers = vec![Answer::ReplyLost];
    trusted_at(&url);
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    assert!(matches!(
        add_device(checked(session_id)).await.unwrap(),
        TrustedPairingDto::Added { .. }
    ));
    assert_eq!(
        relay.lock().unwrap().uploads.len(),
        1,
        "it worked, so no second upload"
    );
    assert!(matches!(n.await.unwrap(), Ok(Flow::Joined(..))));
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
    let mailbox = Mailbox::new(&url, &[8; 16], None).unwrap();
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
        .contains("Sign out"));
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
    let mailbox = Mailbox::new(&url, &session_id, None).unwrap();
    // N claims T's own id, with another key.
    let n = tokio::spawn(async move {
        new_flow(
            code,
            &mailbox,
            Instant::now() + Duration::from_secs(5),
            session_id,
            (Zeroizing::new(N_SEED), Uuid::from_u128(1)),
            "Kitchen PC".into(),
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
