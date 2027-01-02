//! N's staged pairing: the anchor checks, the question's three answers, the start-up rules,
//! and a password sign-in over a staged record (CRYPTO_SPEC §15.4, §15.7).

use super::super::pairing_staged::*;
use super::*;
use yapstack_common::auth::{AccountKeysResponse, VaultKeyEnvelope};
use yapstack_crypto::rotation::{seal_envelope, Keyring, Recipient};
use yapstack_sync_client::device_list::LIST_OF_ANOTHER_ACCOUNT;
use yapstack_sync_client::keys::EARLIER_KEYS_UNREADABLE as UNREADABLE;
use yapstack_sync_client::pairing_staged::PAIR_AGAIN;

const OTHER_TENANT: u128 = 78;

/// Runs a pairing until N has staged its record, then signs T out, so that this process is
/// the new device: signed out, with no device id of its own. Returns the number and T's
/// session.
async fn staged_at(url: &str) -> (String, Session) {
    trusted_at(url);
    forget_identity();
    let (number, session_id, n) = until_number(url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    assert!(matches!(n.await.unwrap(), Ok(Flow::Staged(..))));
    let t = load_session().unwrap().unwrap();
    clear_session().unwrap();
    (number, t)
}

fn forget_identity() {
    store_delete(KEYCHAIN_ACCOUNT_IDENTITY, DELETE_REASON_SIGN_OUT).unwrap();
    reset_cache_for_test();
}

fn identity_id() -> Option<Uuid> {
    load_identity_from_store(&DesktopStore)
        .unwrap()
        .map(|id| id.client_id)
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

fn finish() {
    let _ = delete_staged();
    forget_identity();
    let _ = clear_session();
}

// ----- Yes -----

#[tokio::test]
async fn yes_publishes_the_session_and_moves_the_anchor() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    assert!(load_session().unwrap().is_none(), "signed out until Yes");
    assert_eq!(identity_id(), None, "no id until Yes");
    let staged = load_staged().unwrap().unwrap().session;
    mark_declined(&staged).unwrap();

    answer_yes().await.unwrap();

    let s = load_session().unwrap().expect("published");
    assert_eq!(s.client_id, Uuid::from_u128(N_ID));
    assert_eq!(s.tenant_id, Uuid::from_u128(TENANT));
    // The renewed tokens, not the ones from pair/finish.
    assert_eq!(s.bearer, "t-access");
    assert_eq!(s.refresh_token.as_deref(), Some("t-refresh-2"));
    assert_eq!(relay.lock().unwrap().renewals, ["n-refresh"]);
    assert_eq!(identity_id(), Some(Uuid::from_u128(N_ID)), "id copied");
    let anchor = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    assert_eq!(anchor.roster_counter, 5);
    assert!(load_staged().unwrap().is_none(), "record deleted");
    assert!(
        !was_declined(&staged).unwrap(),
        "pairing clears the declined flag"
    );
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

#[tokio::test]
async fn yes_while_offline_keeps_the_question() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    relay.lock().unwrap().renewal_unreachable = true;
    assert_eq!(answer_yes().await, Err(YesStopped::Offline));
    assert_eq!(staged_question().unwrap().unwrap().number, number);
    assert!(load_session().unwrap().is_none());
    finish();
}

#[tokio::test]
async fn yes_refused_by_the_relay_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    relay.lock().unwrap().refuse_renewal = true;
    assert_eq!(answer_yes().await, Err(YesStopped::SignInAgain));
    assert!(load_staged().unwrap().is_none());
    assert!(load_session().unwrap().is_none());
    finish();
}

/// "Not now", then a sign-in with the password, then Yes: the record isn't used.
#[tokio::test]
async fn yes_after_another_sign_in_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (_, t) = staged_at(&url).await;
    store_session(&t).unwrap();
    assert_eq!(answer_yes().await, Err(YesStopped::PairAgain));
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert!(relay.lock().unwrap().renewals.is_empty(), "no renewal");
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    assert_eq!(load_session().unwrap().unwrap().client_id, t.client_id);
    finish();
}

/// A sign-in that happens while Yes renews: the check under the lock stops it.
#[tokio::test]
async fn yes_checks_the_starting_point_again_after_renewing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (_, t) = staged_at(&url).await;
    relay.lock().unwrap().hold = Some(("POST /auth/refresh", Duration::from_millis(1500)));
    let yes = tokio::spawn(answer_yes());
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    store_session(&t).unwrap();
    assert_eq!(yes.await.unwrap(), Err(YesStopped::PairAgain));
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
    assert_eq!(load_session().unwrap().unwrap().client_id, t.client_id);
    assert_eq!(identity_id(), None, "nothing copied");
    finish();
}

#[tokio::test]
async fn yes_with_another_device_id_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    store_identity(&DeviceIdentity {
        client_id: Uuid::from_u128(55),
        device_sk_b64: B64.encode([5u8; 32]),
    })
    .unwrap();
    assert_eq!(answer_yes().await, Err(YesStopped::PairAgain));
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    assert_eq!(identity_id(), Some(Uuid::from_u128(55)), "left alone");
    finish();
}

/// An older app signed in and out after "Not now" and moved the anchor forward. Yes checks
/// the anchor again before it copies or publishes anything.
#[tokio::test]
async fn yes_checks_the_anchor_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut anchor = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    anchor.roster_counter = 9;
    saved_list::store_account_anchor(&url, EMAIL, &anchor).unwrap();
    assert_eq!(answer_yes().await, Err(YesStopped::PairAgain));
    settle().await;
    assert!(load_session().unwrap().is_none());
    assert_eq!(identity_id(), None, "nothing copied");
    assert!(load_staged().unwrap().is_none());
    // The renewed sign-in is ended.
    assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
    finish();
}

/// Another account is saved here by the time of Yes. If it has the staged key, a new code leads to
/// the sentence about that. If it has its own, the person can forget it first.
#[tokio::test]
async fn yes_checks_for_another_account_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let cases = [
        (KEY, true, YesStopped::PairAgain),
        (KEY, false, YesStopped::PairAgain),
        ([8; 32], false, YesStopped::KnowsAnotherAccount),
    ];
    for (key, forgotten, stopped) in cases {
        let (url, relay) = serve(relay_with_list());
        staged_at(&url).await;
        another_account(&url, &key, forgotten);
        let anchor = anchor_now(&url);
        assert_eq!(answer_yes().await, Err(stopped));
        settle().await;
        assert!(load_session().unwrap().is_none());
        assert!(load_staged().unwrap().is_none());
        assert_eq!(anchor_now(&url), anchor);
        assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
        finish();
    }
}

/// Makes the account saved here another one with this key.
fn another_account(url: &str, key: &[u8; 32], forgotten: bool) {
    let mut a = saved_list::load_account_anchor(url, EMAIL)
        .unwrap()
        .unwrap();
    a.tenant_id = Uuid::from_u128(OTHER_TENANT);
    a.list_key = Some(B64.encode(roster_verifying_pub(key)));
    a.forgotten = forgotten;
    saved_list::store_account_anchor(url, EMAIL, &a).unwrap();
}

#[tokio::test]
async fn yes_after_thirty_days_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut r = load_staged().unwrap().unwrap();
    r.renewed_at -= 30 * 24 * 60 * 60;
    write_staged(&r).unwrap();
    assert_eq!(answer_yes().await, Err(YesStopped::PairAgain));
    assert!(load_staged().unwrap().is_none());
    assert!(relay.lock().unwrap().renewals.is_empty());
    finish();
}

// ----- Yes, when the account's key may have changed -----

const NEW_KEY: [u8; 32] = [10; 32];

fn keys_before(epoch: u32) -> Keyring {
    let mut keyring = Keyring::new();
    if epoch == 1 {
        keyring.add(0, &KEY);
    }
    keyring
}

/// What the relay answers a device at `after` for `list`, which is under [`KEY`] at epoch 0 and
/// [`NEW_KEY`] at epoch 1.
fn keys_for(after: u32, list: &SignedRoster) -> AccountKeysResponse {
    let epoch = list.vault_key_epoch;
    let tenant = Uuid::from_u128(TENANT);
    let key = if epoch == 0 { KEY } else { NEW_KEY };
    let (device_list, signature, _) = sign_roster_for_upload(list, &key).unwrap();
    let (id, public_key) = (Uuid::from_u128(N_ID), public_key(&N_SEED));
    let n = Recipient {
        client_id: id.as_bytes(),
        public_key: &public_key,
    };
    let envelope = |from: u32| VaultKeyEnvelope {
        from_epoch: from,
        to_epoch: from + 1,
        envelope: B64.encode(seal_envelope(tenant.as_bytes(), from, &KEY, &NEW_KEY, &n).unwrap()),
    };
    AccountKeysResponse {
        vault_key_epoch: epoch,
        device_list,
        signature,
        wrapped_keyring: (epoch > 0).then(|| {
            B64.encode(
                keys_before(epoch)
                    .seal(&key, tenant.as_bytes(), epoch)
                    .unwrap(),
            )
        }),
        envelopes: (after..epoch).map(envelope).collect(),
    }
}

fn earlier_keys(s: &Session) -> Vec<(u32, [u8; 32])> {
    let keyring = s.keyring().unwrap();
    keyring.newest_first().map(|(e, k)| (e, *k)).collect()
}

fn ok(keys: &AccountKeysResponse) -> Option<Option<Reply>> {
    Some(json(200, serde_json::to_value(keys).unwrap()))
}

/// The account's list with `change` made to it, as the next one.
fn next_list(relay: &Arc<Mutex<Relay>>, change: impl FnOnce(&mut SignedRoster)) -> SignedRoster {
    let mut list = relay.lock().unwrap().list.clone().unwrap().0;
    list.counter += 1;
    change(&mut list);
    list
}

fn anchor_now(url: &str) -> Option<String> {
    let anchor = saved_list::load_account_anchor(url, EMAIL).unwrap();
    anchor.map(|a| serde_json::to_string(&a).unwrap())
}

/// The key changed while the question waited. The anchor saved here has the earlier key, which
/// the keyring from the relay proves.
#[tokio::test]
async fn yes_takes_the_key_the_account_has_now() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let list = next_list(&relay, |l| {
        l.vault_key_epoch = 1;
        l.devices.push(entry(9, &[9; 32]));
    });
    relay.lock().unwrap().keys = ok(&keys_for(0, &list));
    answer_yes().await.unwrap();
    let s = load_session().unwrap().expect("published");
    assert_eq!((s.epoch, s.vault_key().unwrap()), (1, NEW_KEY));
    assert_eq!(earlier_keys(&s), [(0, KEY)]);
    assert_eq!(s.roster_counter, 6);
    assert_eq!(s.refresh_token.as_deref(), Some("t-refresh-2"));
    let a = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    assert_eq!((a.epoch, a.roster_counter), (1, 6));
    assert_eq!(a.list_key, Some(B64.encode(roster_verifying_pub(&NEW_KEY))));
    // Added since the question was shown, so the person is told.
    let added = device_notices::added_devices(&s).unwrap();
    let names: Vec<&str> = added.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, ["Device 9"]);
    assert!(load_staged().unwrap().is_none());
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// The key changed before the pairing, so the pairing has the new one. Yes brings the one before.
#[tokio::test]
async fn yes_brings_the_keys_from_before_the_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let list = staged_under_the_new_key(&relay);
    relay.lock().unwrap().keys = ok(&keys_for(1, &list));
    answer_yes().await.unwrap();
    let s = load_session().unwrap().expect("published");
    assert_eq!((s.epoch, s.vault_key().unwrap()), (1, NEW_KEY));
    assert_eq!(earlier_keys(&s), [(0, KEY)]);
    assert_eq!(s.roster_counter, 6);
    finish();
}

/// A computer without a saved account takes the staged list first, so a device that left it while
/// the question waited was removed.
#[tokio::test]
async fn a_device_removed_while_the_question_waited_is_remembered() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for epoch in [0, 1] {
        let (url, relay) = serve(relay_with_list());
        staged_at(&url).await;
        saved_list::clear_account_anchor(&url, EMAIL).unwrap();
        let list = next_list(&relay, |l| {
            l.vault_key_epoch = epoch;
            l.devices.remove(0);
        });
        relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        answer_yes().await.unwrap();
        let a = saved_list::load_account_anchor(&url, EMAIL)
            .unwrap()
            .unwrap();
        let removed: Vec<_> = a.removed.iter().map(|d| d.fingerprint.as_str()).collect();
        let gone = sha256_fingerprint(&public_key(&T_SEED));
        assert_eq!(removed, [gone], "epoch {epoch}");
        finish();
    }
}

/// Makes the staged record one of a pairing at epoch 1. Returns its list.
fn staged_under_the_new_key(relay: &Arc<Mutex<Relay>>) -> SignedRoster {
    let list = next_list(relay, |l| l.vault_key_epoch = 1);
    let mut r = load_staged().unwrap().unwrap();
    r.session.epoch = 1;
    r.session.vault_key_b64 = B64.encode(NEW_KEY);
    r.session.roster_counter = list.counter as i64;
    r.session.roster_fingerprint = Some(sign_roster_for_upload(&list, &NEW_KEY).unwrap().2);
    r.roster = list.clone();
    write_staged(&r).unwrap();
    list
}

/// Each of these ends the pairing, and nothing that was here before it changes. A new computer has
/// no saved account, which would stop some of them too.
#[tokio::test]
async fn an_answer_that_fails_a_check_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    type Case = (&'static str, fn(&Arc<Mutex<Relay>>, &str));
    let cases: [Case; 12] = [
        ("another envelope", |relay, _| {
            let list = next_list(relay, |l| l.vault_key_epoch = 1);
            let mut keys = keys_for(0, &list);
            keys.envelopes[0].envelope = B64.encode([1u8; 80]);
            relay.lock().unwrap().keys = ok(&keys);
        }),
        ("no longer listed under the new key", |relay, _| {
            let list = next_list(relay, |l| {
                l.vault_key_epoch = 1;
                l.devices.pop();
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("another name under the new key", |relay, _| {
            let list = next_list(relay, |l| {
                l.vault_key_epoch = 1;
                l.devices[1].label = "Office PC".into();
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("another name under the same key", |relay, _| {
            let list = next_list(relay, |l| l.devices[1].label = "Office PC".into());
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("its name on another device", |relay, _| {
            let list = next_list(relay, |l| {
                let mut other = entry(9, &[9; 32]);
                other.label = std::mem::replace(&mut l.devices[1].label, "Office PC".into());
                l.devices.push(other);
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("an older list", |relay, _| {
            let list = next_list(relay, |l| l.counter -= 2);
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("another list with the same counter", |relay, _| {
            let list = next_list(relay, |l| {
                l.counter -= 1;
                l.devices.push(entry(9, &[9; 32]));
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("no longer listed under the same key", |relay, _| {
            let list = next_list(relay, |l| {
                l.devices.pop();
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("a removed device under the same key", |relay, url| {
            remember_removed(url, &[9; 32]);
            let list = next_list(relay, |l| l.devices.push(entry(9, &[9; 32])));
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("a removed device under the new key", |relay, url| {
            remember_removed(url, &[9; 32]);
            let list = next_list(relay, |l| {
                l.vault_key_epoch = 1;
                l.devices.push(entry(9, &[9; 32]));
            });
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("an earlier key than the staged one", |relay, _| {
            let list = relay.lock().unwrap().list.clone().unwrap().0;
            staged_under_the_new_key(relay);
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
        }),
        ("no such route after a change", |relay, _| {
            staged_under_the_new_key(relay);
        }),
    ];
    for (name, make) in cases {
        for knows_account in [true, false] {
            // What was removed is known from the saved account.
            if !knows_account && name.starts_with("a removed device") {
                continue;
            }
            let (url, relay) = serve(relay_with_list());
            staged_at(&url).await;
            if !knows_account {
                saved_list::clear_account_anchor(&url, EMAIL).unwrap();
            }
            let name = format!("{name}, account known: {knows_account}");
            make(&relay, &url);
            let anchor = anchor_now(&url);
            assert_eq!(answer_yes().await, Err(YesStopped::PairAgain), "{name}");
            settle().await;
            assert!(load_staged().unwrap().is_none(), "{name}");
            assert!(load_session().unwrap().is_none(), "{name}");
            assert_eq!(identity_id(), None, "{name}");
            assert_eq!(anchor_now(&url), anchor, "{name}");
            assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"], "{name}");
            finish();
        }
    }
}

fn remember_removed(url: &str, seed: &[u8; 32]) {
    let mut a = saved_list::load_account_anchor(url, EMAIL)
        .unwrap()
        .unwrap();
    a.removed.push(AnchorMember {
        fingerprint: sha256_fingerprint(&public_key(seed)),
        label: "Gone".into(),
    });
    saved_list::store_account_anchor(url, EMAIL, &a).unwrap();
}

/// The relay renews and then says nothing about the key: only the new tokens are saved, the
/// question stays, and both answers work with them.
#[tokio::test]
async fn no_answer_about_the_key_keeps_the_question() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let silent = [None, json(500, serde_json::json!({}))];
    for (i, reply) in silent.into_iter().enumerate() {
        let (url, relay) = serve(relay_with_list());
        let (number, _) = staged_at(&url).await;
        let mut r = load_staged().unwrap().unwrap();
        r.renewed_at -= 29 * 24 * 60 * 60;
        write_staged(&r).unwrap();
        relay.lock().unwrap().keys = Some(reply);
        assert_eq!(answer_yes().await, Err(YesStopped::Offline));
        assert_eq!(staged_question().unwrap().unwrap().number, number);
        assert!(load_session().unwrap().is_none());
        let left = load_staged().unwrap().unwrap();
        assert!(!left.confirmed);
        assert_eq!(left.session.bearer, "t-access");
        assert_eq!(left.session.refresh_token.as_deref(), Some("t-refresh-2"));
        assert!(unix_now() - left.renewed_at < 60, "the 30 days start again");
        // As after a restart.
        apply_start_rules();
        settle().await;
        assert!(relay.lock().unwrap().signed_out.is_empty());
        if i == 0 {
            let list = relay.lock().unwrap().list.clone().unwrap().0;
            relay.lock().unwrap().keys = ok(&keys_for(0, &list));
            answer_yes().await.unwrap();
            assert!(load_session().unwrap().is_some());
            let renewals = relay.lock().unwrap().renewals.clone();
            assert_eq!(renewals, ["n-refresh", "t-refresh-2"]);
        } else {
            answer_no().await;
            assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
            assert!(load_staged().unwrap().is_none());
        }
        finish();
    }
}

#[tokio::test]
async fn a_sign_in_refused_for_the_key_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for (status, code) in [(401, "unauthorized"), (403, "forbidden")] {
        let (url, relay) = serve(relay_with_list());
        staged_at(&url).await;
        relay.lock().unwrap().keys = Some(json(status, serde_json::json!({ "code": code })));
        assert_eq!(answer_yes().await, Err(YesStopped::SignInAgain));
        assert!(load_staged().unwrap().is_none());
        assert!(load_session().unwrap().is_none());
        settle().await;
        assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
        finish();
    }
}

/// Another pairing's record is there when the relay refuses the renewal, refuses the question about
/// the key, or answers it with a list that fails a check. Yes leaves that record alone.
#[tokio::test]
async fn a_refusal_leaves_another_record_alone() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for case in ["renewal refused", "401", "403", "older list"] {
        let (url, relay) = serve(relay_with_list());
        staged_at(&url).await;
        let older = next_list(&relay, |l| l.counter -= 2);
        let renews = case != "renewal refused";
        {
            let mut relay = relay.lock().unwrap();
            relay.refuse_renewal = !renews;
            relay.keys = match case {
                "401" => Some(json(401, serde_json::json!({ "code": "unauthorized" }))),
                "403" => Some(json(403, serde_json::json!({ "code": "forbidden" }))),
                _ => ok(&keys_for(0, &older)),
            };
            let request = if renews {
                "GET /account/keys"
            } else {
                "POST /auth/refresh"
            };
            relay.hold = Some((request, Duration::from_millis(1500)));
        }
        let yes = tokio::spawn(answer_yes());
        for _ in 0..100 {
            if relay.lock().unwrap().held {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(relay.lock().unwrap().held, "{case}");
        let mut other = load_staged().unwrap().unwrap();
        other.session.refresh_token = Some("another-refresh".into());
        write_staged(&other).unwrap();
        assert_eq!(yes.await.unwrap(), Err(YesStopped::PairAgain), "{case}");
        settle().await;
        let left = load_staged().unwrap().map(|r| r.session.refresh_token);
        assert_eq!(left, Some(Some("another-refresh".into())), "{case}");
        let ended: &[&str] = if renews { &["t-refresh-2"] } else { &[] };
        assert_eq!(relay.lock().unwrap().signed_out, ended, "{case}");
        finish();
    }
}

/// The second write fails. The record is the one from the first, so the next Yes works.
#[tokio::test]
async fn a_failed_confirmation_keeps_the_question() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    let list = next_list(&relay, |l| l.vault_key_epoch = 1);
    relay.lock().unwrap().keys = ok(&keys_for(0, &list));
    let anchor = anchor_now(&url);
    fail_at(Some("confirm"));
    let yes = answer_yes().await;
    fail_at(None);
    assert_eq!(yes, Err(YesStopped::StorageUnreadable));
    assert_eq!(staged_question().unwrap().unwrap().number, number);
    assert_eq!(anchor_now(&url), anchor);
    let left = load_staged().unwrap().unwrap().session;
    assert_eq!(left.epoch, 0);
    assert_eq!(left.refresh_token.as_deref(), Some("t-refresh-2"));
    answer_yes().await.unwrap();
    assert_eq!(load_session().unwrap().unwrap().epoch, 1);
    finish();
}

/// While Yes asks for the key: another sign-in here, then another record. Neither is touched.
#[tokio::test]
async fn yes_checks_again_after_asking_for_the_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for signs_in in [true, false] {
        let (url, relay) = serve(relay_with_list());
        let (_, t) = staged_at(&url).await;
        {
            let mut relay = relay.lock().unwrap();
            let list = relay.list.clone().unwrap().0;
            relay.keys = ok(&keys_for(0, &list));
            relay.hold = Some(("GET /account/keys", Duration::from_millis(1500)));
        }
        let yes = tokio::spawn(answer_yes());
        for _ in 0..100 {
            if relay.lock().unwrap().held {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if signs_in {
            store_session(&t).unwrap();
        } else {
            let mut other = load_staged().unwrap().unwrap();
            other.session.refresh_token = Some("another-refresh".into());
            write_staged(&other).unwrap();
        }
        assert_eq!(yes.await.unwrap(), Err(YesStopped::PairAgain));
        settle().await;
        assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
        assert_eq!(identity_id(), None, "nothing copied");
        let live = load_session().unwrap().map(|s| s.client_id);
        assert_eq!(live, signs_in.then_some(t.client_id));
        // The other record is another pairing's, so it stays as it is.
        let left = load_staged().unwrap().map(|r| r.session.refresh_token);
        let others = Some("another-refresh".to_string());
        assert_eq!(left, (!signs_in).then_some(others));
        finish();
    }
}

// ----- No -----

#[tokio::test]
async fn no_ends_the_sign_in_and_drops_everything() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    answer_no().await;
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    assert!(load_staged().unwrap().is_none());
    assert!(load_session().unwrap().is_none());
    assert_eq!(identity_id(), None);
    finish();
}

// ----- At start -----

#[tokio::test]
async fn at_start_a_record_published_already_is_only_deleted() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    // Stopped after publishing, before deleting the record.
    let mut r = load_staged().unwrap().unwrap();
    r.confirmed = true;
    write_staged(&r).unwrap();
    store_session(&r.session).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert!(relay.lock().unwrap().signed_out.is_empty());
    assert!(load_session().unwrap().is_some(), "still signed in");
    finish();
}

/// Confirmed and nothing signed in: a stop before publishing looks like a sign-out with an
/// older app, so the sign-in never comes back.
#[tokio::test]
async fn at_start_a_confirmed_record_without_a_session_is_dropped() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut r = load_staged().unwrap().unwrap();
    r.confirmed = true;
    write_staged(&r).unwrap();
    store_set("pairing-identity-v1", "{}").unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    assert!(load_session().unwrap().is_none());
    assert!(store_get("pairing-identity-v1").unwrap().is_none());
    finish();
}

#[tokio::test]
async fn at_start_another_session_drops_the_record() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let r = load_staged().unwrap().unwrap();
    let mut t = load_staged().unwrap().unwrap().session;
    t.client_id = Uuid::from_u128(1);
    store_session(&t).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    // Confirmed, with another device signed in at the same account: dropped too.
    write_staged(&StagedRecord {
        confirmed: true,
        ..r
    })
    .unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh", "n-refresh"]);
    finish();
}

#[tokio::test]
async fn at_start_a_waiting_question_stays() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    apply_start_rules();
    settle().await;
    assert_eq!(staged_question().unwrap().unwrap().number, number);
    assert!(relay.lock().unwrap().signed_out.is_empty());
    // After thirty days it goes.
    let mut r = load_staged().unwrap().unwrap();
    r.renewed_at -= 30 * 24 * 60 * 60;
    write_staged(&r).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    finish();
}

// ----- Other ways in -----

/// "Not now", then a sign-in with the password in the same app: the record goes at once,
/// with its sign-in.
#[tokio::test]
async fn a_password_sign_in_drops_the_staged_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (_, t) = staged_at(&url).await;
    saved_list::store_signed_in(&t, &first_list(), false).unwrap();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    finish();
}

#[tokio::test]
async fn reading_a_code_waits_for_the_question() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    staged_at(&url).await;
    let other = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    let refused = read_code(&other.code().to_text()).await.unwrap_err();
    assert!(refused.contains("Answer the question"), "{refused}");
    assert!(load_staged().unwrap().is_some());
    // Staging never replaces a record that is there.
    let staged = load_staged().unwrap().unwrap();
    let mut other = load_staged().unwrap().unwrap();
    other.number = "0000".into();
    assert!(stage(&other).is_err());
    assert_eq!(load_staged().unwrap().unwrap().number, staged.number);
    finish();
}

/// Reading a code settles a leftover record first, as at start: here one that Yes confirmed
/// and didn't publish. It would block every new code until the next start.
#[tokio::test]
async fn a_leftover_record_doesnt_block_a_new_code() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut r = load_staged().unwrap().unwrap();
    r.confirmed = true;
    write_staged(&r).unwrap();
    let new = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    let read = read_code(&new.code().to_text()).await.unwrap();
    assert!(matches!(read, NewPairingDto::Read { .. }), "{read:?}");
    assert!(load_staged().unwrap().is_none());
    settle().await;
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    forget_pairings().await;
    finish();
}

/// A refusal at staging: nothing is staged, the sign-in is ended, and the other computer
/// gets no M6, so it never shows the setup as finished.
#[tokio::test]
async fn a_refusal_at_staging_sends_no_m6() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.hold = Some(("POST /auth/pair/finish", Duration::from_millis(1500)));
    let (url, relay) = serve(r);
    trusted_at(&url);
    forget_identity();
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    // While N signs in, an anchor of another account appears at this address.
    let mut other = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    other.tenant_id = Uuid::from_u128(OTHER_TENANT);
    other.list_key = Some(B64.encode(roster_verifying_pub(&[8; 32])));
    saved_list::store_account_anchor(&url, EMAIL, &other).unwrap();
    assert!(matches!(
        n.await.unwrap(),
        Ok(Flow::KnowsAnotherAccount { .. })
    ));
    assert!(load_staged().unwrap().is_none());
    let r = relay.lock().unwrap();
    assert!(!r.slots.contains_key(&6), "no M6");
    assert_eq!(r.signed_out, ["n-refresh"]);
    drop(r);
    finish();
}

// ----- Staging after the account's key changed (§16.2) -----

/// [`KEY`] as the key before [`NEW_KEY`], sealed for `epoch`.
fn sealed_keyring(earlier: &[u8; 32], epoch: u32) -> Option<String> {
    let mut keyring = Keyring::new();
    keyring.add(0, earlier);
    let tenant = Uuid::from_u128(TENANT);
    let sealed = keyring.seal(&NEW_KEY, tenant.as_bytes(), epoch).unwrap();
    Some(B64.encode(sealed))
}

/// Pairs an account at epoch 1. This computer was signed out before the change, so its anchor is the
/// one from epoch 0, unless `before_staging` changes what is saved here. That runs while the relay
/// answers the sign-in.
async fn pairs_after_a_change(
    keyring: Option<String>,
    before_staging: impl FnOnce(&str),
) -> (String, Arc<Mutex<Relay>>, Result<Flow, PairStop>) {
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_identity();
    let old = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    let list = next_list(&relay, |l| l.vault_key_epoch = 1);
    let (_, signature, fingerprint) = sign_roster_for_upload(&list, &NEW_KEY).unwrap();
    let mut t = load_session().unwrap().unwrap();
    (t.vault_key_b64, t.epoch) = (B64.encode(NEW_KEY), 1);
    (t.roster_counter, t.roster_fingerprint) = (list.counter as i64, Some(fingerprint));
    t.set_keyring(&keys_before(1));
    store_session(&t).unwrap();
    saved_list::store_anchor(&t, Some(&list)).unwrap();
    {
        let mut relay = relay.lock().unwrap();
        relay.list = Some((list, signature));
        relay.finish_keyring = keyring;
        relay.hold = Some(("POST /auth/pair/finish", Duration::from_millis(1500)));
    }
    let (number, session_id, n) = until_number(&url).await;
    compare_number(&number).await.unwrap();
    add_device(checked(session_id)).await.unwrap();
    assert!(relay.lock().unwrap().slots.contains_key(&5), "the grant");
    saved_list::store_account_anchor(&url, EMAIL, &old).unwrap();
    before_staging(&url);
    let result = n.await.unwrap();
    clear_session().unwrap();
    // Signing T out kept its anchor, which is N's here.
    (url, relay, result)
}

/// Signed out before the key changed, then paired: the relay's keyring proves the change, and the
/// earlier key is there from then on. The same if the person forgot that account.
#[tokio::test]
async fn a_computer_signed_out_before_a_key_change_can_be_paired() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for forgotten in [false, true] {
        let (url, relay, flow) = pairs_after_a_change(sealed_keyring(&KEY, 1), |url| {
            if forgotten {
                saved_list::forget_account_anchor(url, EMAIL).unwrap();
            }
        })
        .await;
        assert!(matches!(flow, Ok(Flow::Staged(..))));
        let staged = load_staged().unwrap().unwrap().session;
        assert_eq!((staged.epoch, staged.vault_key().unwrap()), (1, NEW_KEY));
        assert_eq!(earlier_keys(&staged), [(0, KEY)]);
        let list = relay.lock().unwrap().list.clone().unwrap().0;
        relay.lock().unwrap().keys = ok(&keys_for(1, &list));
        answer_yes().await.unwrap();
        let s = load_session().unwrap().expect("published");
        assert_eq!((s.epoch, s.vault_key().unwrap()), (1, NEW_KEY));
        assert_eq!(earlier_keys(&s), [(0, KEY)]);
        let a = saved_list::load_account_anchor(&url, EMAIL)
            .unwrap()
            .unwrap();
        assert_eq!(a.list_key, Some(B64.encode(roster_verifying_pub(&NEW_KEY))));
        finish();
    }
}

/// A keyring never has the current key, so an anchor with that one needs no proof.
#[tokio::test]
async fn an_anchor_with_the_new_key_needs_no_proof() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (_, _, flow) = pairs_after_a_change(sealed_keyring(&[7; 32], 1), |url| {
        let mut a = saved_list::load_account_anchor(url, EMAIL)
            .unwrap()
            .unwrap();
        (a.epoch, a.list_key) = (1, Some(B64.encode(roster_verifying_pub(&NEW_KEY))));
        saved_list::store_account_anchor(url, EMAIL, &a).unwrap();
    })
    .await;
    assert!(matches!(flow, Ok(Flow::Staged(..))));
    finish();
}

/// Each stop comes before anything is staged. What is saved here stays, also another pairing's
/// waiting record, and only this pairing's sign-in ends.
#[tokio::test]
async fn staging_stops_without_a_whole_keyring_or_a_proven_key() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let removed = format!("{} {PAIR_AGAIN}", ListRefused::BringsBackRemoved.sentence());
    let good = || sealed_keyring(&KEY, 1);
    let no_account: fn(&str) = |url| saved_list::clear_account_anchor(url, EMAIL).unwrap();
    let as_it_is: fn(&str) = |_| ();
    let t_removed: fn(&str) = |url| remember_removed(url, &T_SEED);
    let earlier_known: fn(&str) = |url| another_account(url, &KEY, true);
    let key_known: fn(&str) = |url| another_account(url, &NEW_KEY, false);
    let waiting: fn(&str) = |_| write_staged(&waiting_record()).unwrap();
    let damaged = Some(B64.encode([1; 109]));
    let cases = [
        ("missing", None, as_it_is, UNREADABLE),
        ("missing, nothing saved", None, no_account, UNREADABLE),
        ("missing, another record waits", None, waiting, UNREADABLE),
        ("damaged", damaged, as_it_is, UNREADABLE),
        (
            "of another epoch",
            sealed_keyring(&KEY, 2),
            as_it_is,
            UNREADABLE,
        ),
        (
            "without the saved key",
            sealed_keyring(&[7; 32], 1),
            as_it_is,
            PAIR_AGAIN,
        ),
        (
            "an earlier key of a forgotten account",
            good(),
            earlier_known,
            LIST_OF_ANOTHER_ACCOUNT,
        ),
        (
            "the key of another account",
            good(),
            key_known,
            LIST_OF_ANOTHER_ACCOUNT,
        ),
        (
            "a removed device on the list",
            good(),
            t_removed,
            removed.as_str(),
        ),
        ("another record waits", good(), waiting, PAIR_AGAIN),
    ];
    for (name, keyring, before, sentence) in cases {
        let mut anchor = None;
        let (url, relay, flow) = pairs_after_a_change(keyring, |url| {
            before(url);
            anchor = anchor_now(url);
        })
        .await;
        let Err(PairStop(why)) = flow else {
            panic!("{name}: it was staged");
        };
        assert_eq!(why, sentence, "{name}");
        settle().await;
        assert_eq!(anchor_now(&url), anchor, "{name}");
        let left = load_staged().unwrap().map(|r| r.session.refresh_token);
        let other = name
            .contains("another record")
            .then(|| Some("another-refresh".to_string()));
        assert_eq!(left, other, "{name}");
        let relay = relay.lock().unwrap();
        assert_eq!(relay.signed_out, ["n-refresh"], "{name}");
        assert!(!relay.slots.contains_key(&6), "{name}: no M6");
        drop(relay);
        finish();
    }
}

fn waiting_record() -> StagedRecord {
    let (mut session, roster) = paired_session();
    session.refresh_token = Some("another-refresh".into());
    StagedRecord {
        session,
        roster,
        number: "1234".into(),
        name: "Device 2".into(),
        started_with: None,
        new_identity: true,
        confirmed: false,
        renewed_at: unix_now(),
    }
}

// ----- The anchor rules (§15.4, §15.7) -----

const ANCHORS: &str = "http://anchors.test";

fn paired_session() -> (Session, SignedRoster) {
    let mut list = first_list();
    list.counter = 5;
    list.devices.push(entry(N_ID, &N_SEED));
    let fingerprint = sign_roster_for_upload(&list, &KEY).unwrap().2;
    let s = Session {
        server_url: ANCHORS.into(),
        email: EMAIL.into(),
        vault_key_b64: B64.encode(KEY),
        epoch: 1,
        tenant_id: Uuid::from_u128(TENANT),
        bearer: String::new(),
        refresh_token: None,
        device_fingerprint: Some(sha256_fingerprint(&public_key(&N_SEED))),
        sync_enabled: false,
        client_id: Uuid::from_u128(N_ID),
        device_sk_b64: B64.encode(N_SEED),
        salt_enc_b64: Some(B64.encode(SALT)),
        roster_counter: 5,
        roster_fingerprint: Some(fingerprint),
        keyring_b64: None,
    };
    (s, list)
}

fn anchor(tenant: u128, counter: i64, fingerprint: Option<&str>) -> AccountAnchor {
    AccountAnchor {
        tenant_id: Uuid::from_u128(tenant),
        epoch: 1,
        salt_enc_b64: Some(B64.encode(SALT)),
        roster_counter: counter,
        roster_fingerprint: fingerprint.map(str::to_owned),
        list_key: None,
        members: None,
        removed: Vec::new(),
        forgotten: false,
    }
}

fn check_with(a: Option<AccountAnchor>) -> Result<(), saved_list::PairedAccountRefused> {
    let (s, list) = paired_session();
    check_these(&s, &list, a)
}

fn check_these(
    s: &Session,
    list: &SignedRoster,
    a: Option<AccountAnchor>,
) -> Result<(), saved_list::PairedAccountRefused> {
    saved_list::clear_account_anchor(ANCHORS, EMAIL).unwrap();
    if let Some(a) = a {
        saved_list::store_account_anchor(ANCHORS, EMAIL, &a).unwrap();
    }
    let result = saved_list::check_paired_account_locked(s, list);
    saved_list::clear_account_anchor(ANCHORS, EMAIL).unwrap();
    result
}

#[tokio::test]
async fn the_anchor_rules_for_a_paired_account() {
    use saved_list::PairedAccountRefused as R;
    let _slot = tests::SESSION_SLOT.lock().await;
    let (s, _) = paired_session();
    let same = s.roster_fingerprint.clone().unwrap();
    let t_fingerprint = sha256_fingerprint(&public_key(&T_SEED));
    let own_fingerprint = s.device_fingerprint.clone().unwrap();
    let member = |fingerprint: &str| AnchorMember {
        fingerprint: fingerprint.into(),
        label: "Gone".into(),
    };
    let key = |k: &[u8; 32]| Some(B64.encode(roster_verifying_pub(k)));
    let cases: Vec<(&str, Option<AccountAnchor>, Result<(), R>)> = vec![
        ("nothing saved", None, Ok(())),
        (
            "the same list",
            Some(anchor(TENANT, 5, Some(&same))),
            Ok(()),
        ),
        (
            "an older saved list",
            Some(anchor(TENANT, 4, Some("x"))),
            Ok(()),
        ),
        (
            "another account",
            Some(anchor(OTHER_TENANT, 0, None)),
            Err(R::OtherAccount),
        ),
        (
            "another account with another key and an older list",
            Some(AccountAnchor {
                list_key: key(&[8; 32]),
                ..anchor(OTHER_TENANT, 4, Some("x"))
            }),
            Err(R::OtherAccount),
        ),
        (
            "another account, forgotten",
            Some(AccountAnchor {
                forgotten: true,
                list_key: key(&[8; 32]),
                ..anchor(OTHER_TENANT, 9, None)
            }),
            Ok(()),
        ),
        (
            "another salt",
            Some(AccountAnchor {
                salt_enc_b64: Some(B64.encode([4u8; 16])),
                ..anchor(TENANT, 5, Some(&same))
            }),
            Err(R::Mismatch),
        ),
        (
            "the same key",
            Some(AccountAnchor {
                list_key: key(&KEY),
                ..anchor(TENANT, 4, Some("x"))
            }),
            Ok(()),
        ),
        (
            "another key, with an older list and a lower epoch",
            Some(AccountAnchor {
                epoch: 0,
                list_key: key(&[8; 32]),
                ..anchor(TENANT, 4, Some("x"))
            }),
            Err(R::Mismatch),
        ),
        (
            "the same key with another epoch",
            Some(AccountAnchor {
                epoch: 0,
                list_key: key(&KEY),
                ..anchor(TENANT, 4, Some("x"))
            }),
            Err(R::Mismatch),
        ),
        (
            "no key saved, by an earlier version: nothing to compare",
            Some(AccountAnchor {
                epoch: 2,
                ..anchor(TENANT, 4, Some("x"))
            }),
            Ok(()),
        ),
        (
            "a newer saved list",
            Some(anchor(TENANT, 6, Some("x"))),
            Err(R::List(ListRefused::Older)),
        ),
        (
            "another list at the same counter",
            Some(anchor(TENANT, 5, Some("x"))),
            Err(R::List(ListRefused::Different)),
        ),
        (
            "a newer list saved by a forgotten anchor of this account",
            Some(AccountAnchor {
                forgotten: true,
                ..anchor(TENANT, 6, Some("x"))
            }),
            Err(R::List(ListRefused::Older)),
        ),
        (
            "a device a forgotten anchor saw removed",
            Some(AccountAnchor {
                forgotten: true,
                removed: vec![member(&t_fingerprint)],
                ..anchor(OTHER_TENANT, 0, None)
            }),
            Err(R::List(ListRefused::BringsBackRemoved)),
        ),
        (
            "this device's own key, removed once",
            Some(AccountAnchor {
                removed: vec![member(&own_fingerprint)],
                ..anchor(TENANT, 4, Some("x"))
            }),
            Ok(()),
        ),
    ];
    for (name, a, want) in cases {
        assert_eq!(check_with(a), want, "{name}");
    }
}

/// Each account has keys of its own (§16.2).
#[tokio::test]
async fn a_key_known_from_another_account_stops_a_pairing() {
    use saved_list::PairedAccountRefused as R;
    let _slot = tests::SESSION_SLOT.lock().await;
    let (mut s, list) = paired_session();
    let mut earlier = Keyring::new();
    earlier.add(0, &[8; 32]);
    s.set_keyring(&earlier);
    let key = |k: &[u8; 32]| Some(B64.encode(roster_verifying_pub(k)));
    let another = Err(R::KeyOfAnotherAccount);
    let cases = [
        ("its key", OTHER_TENANT, 1, key(&KEY), another),
        (
            "its key as an earlier one",
            OTHER_TENANT,
            0,
            key(&[8; 32]),
            another,
        ),
        ("the account itself", TENANT, 1, key(&KEY), Ok(())),
        (
            "the account itself, before a change",
            TENANT,
            0,
            key(&[8; 32]),
            Ok(()),
        ),
    ];
    for (name, tenant, epoch, list_key, want) in cases {
        for forgotten in [true, false] {
            let a = AccountAnchor {
                epoch,
                list_key: list_key.clone(),
                forgotten,
                ..anchor(tenant, 4, Some("x"))
            };
            assert_eq!(check_these(&s, &list, Some(a)), want, "{name}, {forgotten}");
        }
    }
    // Saved by an earlier version: there is no key to compare.
    let a = AccountAnchor {
        forgotten: true,
        ..anchor(OTHER_TENANT, 4, Some("x"))
    };
    assert_eq!(check_these(&s, &list, Some(a)), Ok(()));
}

// ----- T reads N's entry back from the accepted list -----

#[test]
fn the_grant_uses_the_entry_on_the_accepted_list() {
    let mut list = first_list();
    list.devices.push(entry(N_ID, &[8; 32]));
    // The key on the list: the grant then refuses one that isn't the paired device's.
    let read = accepted_from(&list, Uuid::from_u128(N_ID), [5; 64]).unwrap();
    assert_eq!(read.client_id, *Uuid::from_u128(N_ID).as_bytes());
    assert_eq!(read.public_key, public_key(&[8; 32]));
    assert_eq!(read.roster_signature, [5; 64]);
    // Missing from the list: no grant.
    assert!(accepted_from(&list, Uuid::from_u128(40), [0; 64]).is_err());
}

// ----- From the review of #347 -----

fn fail_at(point: Option<&'static str>) {
    *FAIL_AT.lock().unwrap() = point;
}

/// The app stops after publishing and before deleting the record: at the next start the
/// confirmed record is only deleted, and the sign-in keeps working.
#[tokio::test]
async fn a_stop_after_publishing_keeps_the_session() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    fail_at(Some("before-delete"));
    let yes = answer_yes().await;
    fail_at(None);
    assert_eq!(yes, Ok(()));
    assert!(load_staged().unwrap().unwrap().confirmed);
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(
        load_session().unwrap().unwrap().client_id,
        Uuid::from_u128(N_ID)
    );
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// The anchor write fails: nothing is published, and the next start drops the confirmed
/// record and ends its sign-in.
#[tokio::test]
async fn a_failed_anchor_write_publishes_nothing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    fail_at(Some("anchor"));
    let yes = answer_yes().await;
    fail_at(None);
    assert_eq!(yes, Err(YesStopped::PairAgain));
    assert!(load_session().unwrap().is_none(), "not published");
    // The confirmed record left behind doesn't block a new code: it is settled first.
    let other = pc::TrustedWaiting::start(pc::RelayAddress::from_saved(&url).unwrap()).unwrap();
    read_code(&other.code().to_text()).await.unwrap();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
    forget_pairings().await;
    finish();
}

#[tokio::test]
async fn yes_moves_the_anchor_forward() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    // The other computer, in this same process, saved the list too: start from nothing.
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    answer_yes().await.unwrap();
    let anchor = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .expect("anchor saved");
    assert_eq!(anchor.roster_counter, 5);
    let own = sha256_fingerprint(&public_key(&N_SEED));
    assert!(anchor.members.unwrap().iter().any(|m| m.fingerprint == own));
    // New to the account: the recovery code it finds is not announced as a change.
    let known = device_notices::account_entry("recovery-code-v1:", &url, EMAIL);
    assert!(store_get(&known).unwrap().unwrap().contains("Joined"));
    drop(relay);
    finish();
}

/// The record changes while Yes renews: the renewed sign-in isn't put into another record.
#[tokio::test]
async fn a_record_replaced_during_the_renewal_isnt_used() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    relay.lock().unwrap().hold = Some(("POST /auth/refresh", Duration::from_millis(1500)));
    let yes = tokio::spawn(answer_yes());
    for _ in 0..100 {
        if relay.lock().unwrap().held {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let mut other = load_staged().unwrap().unwrap();
    other.session.refresh_token = Some("another-refresh".into());
    write_staged(&other).unwrap();
    assert_eq!(yes.await.unwrap(), Err(YesStopped::PairAgain));
    settle().await;
    assert!(load_session().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["t-refresh-2"]);
    let left = load_staged().unwrap().unwrap();
    assert_eq!(
        left.session.refresh_token.as_deref(),
        Some("another-refresh")
    );
    assert!(!left.confirmed);
    finish();
}

/// A confirmed record isn't asked about again, and Yes doesn't renew it.
#[tokio::test]
async fn a_confirmed_record_is_not_asked_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut r = load_staged().unwrap().unwrap();
    r.confirmed = true;
    write_staged(&r).unwrap();
    assert!(staged_question().unwrap().is_none());
    assert_eq!(answer_yes().await, Err(YesStopped::PairAgain));
    assert!(relay.lock().unwrap().renewals.is_empty());
    finish();
}

/// A sign-in that takes the list the person accepted after a restore drops the record too.
#[tokio::test]
async fn the_restore_prompt_sign_in_drops_the_staged_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (_, t) = staged_at(&url).await;
    let mut anchor = saved_list::load_account_anchor(&url, EMAIL)
        .unwrap()
        .unwrap();
    anchor.roster_counter = 9;
    saved_list::store_account_anchor(&url, EMAIL, &anchor).unwrap();
    let list = relay.lock().unwrap().list.clone().unwrap().0;
    assert!(saved_list::store_signed_in(&t, &list, false).is_err());
    assert!(
        load_staged().unwrap().is_some(),
        "a refused sign-in keeps it"
    );
    saved_list::accept_refused_list(false).unwrap();
    saved_list::store_signed_in(&t, &list, false).unwrap();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    finish();
}

/// At start, the live session is the published one only with the same tenant, address and
/// email as well as the same device id.
#[tokio::test]
async fn at_start_the_same_sign_in_means_the_same_account() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    let mut r = load_staged().unwrap().unwrap();
    r.confirmed = true;
    let staged = r.session.clone();
    write_staged(&r).unwrap();
    let mut live = staged.clone();
    live.tenant_id = Uuid::from_u128(OTHER_TENANT);
    store_session(&live).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none(), "another tenant");
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);

    write_staged(&r).unwrap();
    let mut live = staged.clone();
    live.email = "someone-else@example.test".into();
    store_session(&live).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none(), "another email");
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh", "n-refresh"]);

    write_staged(&r).unwrap();
    let mut live = staged;
    live.server_url = "http://elsewhere.test".into();
    store_session(&live).unwrap();
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none(), "another address");
    assert_eq!(
        relay.lock().unwrap().signed_out,
        ["n-refresh", "n-refresh", "n-refresh"]
    );
    finish();
}

#[tokio::test]
async fn at_start_an_unreadable_record_is_deleted() {
    let _slot = tests::SESSION_SLOT.lock().await;
    write_unreadable_staged();
    assert!(load_staged().is_err());
    assert!(has_staged(), "counts until it is settled");
    assert!(staged_question().unwrap().is_none(), "nothing to ask");
    apply_start_rules();
    assert!(matches!(load_staged(), Ok(None)));
    finish();
}

// ----- Storage that can't be read -----

/// Makes an entry of the credential store fail to read. Returns what it was, for [`mend`].
fn break_entry(name: &str) -> Option<String> {
    let was = store_get(name).unwrap();
    store_set(name, "{bad").unwrap();
    was
}

fn mend(name: &str, was: Option<String>) {
    match was {
        Some(json) => store_set(name, &json).unwrap(),
        None => store_delete(name, DELETE_REASON_SIGN_OUT).unwrap(),
    }
    reset_cache_for_test();
}

/// Neither the start nor Yes takes a sign-in that can't be read for no sign-in, or for another
/// one: the question stays, and Yes works once it can be read.
#[tokio::test]
async fn a_question_outlasts_storage_that_cannot_be_read() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    let session = break_entry(KEYCHAIN_ACCOUNT);
    apply_start_rules();
    assert_eq!(answer_yes().await, Err(YesStopped::StorageUnreadable));
    assert_eq!(
        YesStopped::StorageUnreadable.sentence(),
        "Couldn't read this device's password storage. Try again."
    );
    settle().await;
    assert_eq!(staged_question().unwrap().unwrap().number, number);
    assert!(relay.lock().unwrap().renewals.is_empty());
    mend(KEYCHAIN_ACCOUNT, session);
    answer_yes().await.unwrap();
    assert!(load_session().unwrap().is_some());
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// The same with the whole store unreadable, so the record is too. It isn't a damaged record,
/// which the start deletes.
#[tokio::test]
async fn a_record_outlasts_a_store_that_cannot_be_read() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    let good = std::fs::read_to_string(dev_store_path()).unwrap();
    std::fs::write(dev_store_path(), "{bad").unwrap();
    apply_start_rules();
    assert_eq!(answer_yes().await, Err(YesStopped::StorageUnreadable));
    assert_eq!(staged_question().err().as_deref(), Some(STORAGE_UNREADABLE));
    settle().await;
    std::fs::write(dev_store_path(), good).unwrap();
    reset_cache_for_test();
    assert_eq!(staged_question().unwrap().unwrap().number, number);
    answer_yes().await.unwrap();
    assert!(staged_question().unwrap().is_none());
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// The storage stops answering while Yes renews: only the sign-in, then all of it. The question
/// stays, and the next Yes goes on.
#[tokio::test]
async fn a_question_outlasts_storage_that_fails_while_yes_renews() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (number, _) = staged_at(&url).await;
    for everything in [false, true] {
        {
            let mut relay = relay.lock().unwrap();
            relay.hold = Some(("POST /auth/refresh", Duration::from_millis(1500)));
            relay.held = false;
        }
        let yes = tokio::spawn(answer_yes());
        for _ in 0..100 {
            if relay.lock().unwrap().held {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if everything {
            let good = std::fs::read_to_string(dev_store_path()).unwrap();
            std::fs::write(dev_store_path(), "{bad").unwrap();
            assert_eq!(yes.await.unwrap(), Err(YesStopped::StorageUnreadable));
            std::fs::write(dev_store_path(), good).unwrap();
            reset_cache_for_test();
        } else {
            let was = break_entry(KEYCHAIN_ACCOUNT);
            assert_eq!(yes.await.unwrap(), Err(YesStopped::StorageUnreadable));
            mend(KEYCHAIN_ACCOUNT, was);
        }
        assert_eq!(staged_question().unwrap().unwrap().number, number);
        assert!(load_session().unwrap().is_none());
    }
    relay.lock().unwrap().hold = None;
    answer_yes().await.unwrap();
    assert!(load_session().unwrap().is_some());
    settle().await;
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// Stopped after publishing, before the record was deleted. The start may not end the sign-in
/// in it unless it can read that this device isn't signed in with it.
#[tokio::test]
async fn at_start_a_live_sign_in_that_cannot_be_read_is_not_ended() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    fail_at(Some("before-delete"));
    answer_yes().await.unwrap();
    fail_at(None);
    let session = break_entry(KEYCHAIN_ACCOUNT);
    apply_start_rules();
    settle().await;
    assert!(relay.lock().unwrap().signed_out.is_empty());
    mend(KEYCHAIN_ACCOUNT, session);
    assert!(load_staged().unwrap().is_some());
    apply_start_rules();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert!(load_session().unwrap().is_some());
    assert!(relay.lock().unwrap().signed_out.is_empty());
    finish();
}

/// One pairing attempt through the real identity path, until N stops or stages.
async fn attempt(url: &str) -> NewPairingDto {
    let TrustedPairingDto::Showing { code, .. } =
        start_trusted_at(pc::RelayAddress::from_saved(url).unwrap())
            .await
            .unwrap()
    else {
        panic!("no code")
    };
    let t = load_session().unwrap().unwrap();
    clear_session().unwrap();
    read_code(&code).await.unwrap();
    accept_relay().await.unwrap();
    let shown = wait_new(|s| {
        matches!(
            s,
            NewPairingDto::Showing { .. } | NewPairingDto::Stopped { .. }
        )
    })
    .await;
    let number = match shown {
        NewPairingDto::Showing { number, .. } => number,
        NewPairingDto::Stopped { reason } => panic!("N stopped: {reason}"),
        _ => unreachable!(),
    };
    store_session(&t).unwrap();
    wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
    compare_number(&number).await.unwrap();
    let (sid, key, _) = awaiting_identity().await.unwrap();
    add_device(IdentityChecked::for_test(sid, key))
        .await
        .unwrap();
    wait_new(|s| {
        matches!(
            s,
            NewPairingDto::Stopped { .. }
                | NewPairingDto::Joined { .. }
                | NewPairingDto::OtherAccount { .. }
        )
    })
    .await
}

/// A device with no id of its own: an attempt that stops after the other computer added it,
/// then a retry. The retry uses the same id and key, so the list has one entry for it.
#[tokio::test]
async fn a_retry_reuses_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let mut r = relay_with_list();
    r.finish_tenant = Some(OTHER_TENANT);
    let (url, relay) = serve(r);
    trusted_at(&url);
    forget_identity();
    forget_pairing_identity();
    forget_pairings().await;
    let first = attempt(&url).await;
    assert!(matches!(first, NewPairingDto::Stopped { .. }), "{first:?}");
    cancel_trusted().await;
    // The fake relay keeps one set of slots; a new session starts with them empty.
    {
        let mut r = relay.lock().unwrap();
        r.finish_tenant = None;
        r.slots.clear();
    }
    forget_pairings().await;
    let second = attempt(&url).await;
    assert!(matches!(second, NewPairingDto::Joined { .. }), "{second:?}");
    let staged = load_staged().unwrap().unwrap();
    let list = relay.lock().unwrap().list.clone().unwrap().0;
    let others: Vec<Uuid> = list
        .devices
        .iter()
        .map(|d| d.client_id)
        .filter(|id| *id != Uuid::from_u128(1))
        .collect();
    assert_eq!(others, [staged.session.client_id], "one entry, reused");
    assert!(staged.new_identity);
    // Yes copies it, and the saved pairing id goes.
    clear_session().unwrap();
    answer_yes().await.unwrap();
    assert_eq!(identity_id(), Some(staged.session.client_id));
    assert!(store_get("pairing-identity-v1").unwrap().is_none());
    cancel_trusted().await;
    forget_pairings().await;
    finish();
}

/// "No" on a device that had no id drops the id made for pairing: the next attempt makes a
/// new one.
#[tokio::test]
async fn no_drops_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_identity();
    forget_pairing_identity();
    forget_pairings().await;
    let staged = attempt(&url).await;
    assert!(matches!(staged, NewPairingDto::Joined { .. }), "{staged:?}");
    assert!(store_get("pairing-identity-v1").unwrap().is_some());
    clear_session().unwrap();
    answer_no().await;
    assert!(store_get("pairing-identity-v1").unwrap().is_none());
    cancel_trusted().await;
    forget_pairings().await;
    finish();
}

/// The other computer says the id made for pairing belongs to another account: it is
/// replaced at once, and a new code pairs.
#[tokio::test]
async fn an_id_made_for_pairing_known_elsewhere_is_replaced() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_identity();
    forget_pairing_identity();
    forget_pairings().await;
    relay.lock().unwrap().answers = vec![Answer::Code("device_other_account")];
    store_set(
        "pairing-identity-v1",
        &serde_json::to_string(&DeviceIdentity {
            client_id: Uuid::from_u128(4242),
            device_sk_b64: B64.encode([7u8; 32]),
        })
        .unwrap(),
    )
    .unwrap();
    let first = attempt(&url).await;
    assert_eq!(first, NewPairingDto::OtherAccount { own_id: false });
    assert!(store_get("pairing-identity-v1").unwrap().is_none());
    cancel_trusted().await;
    relay.lock().unwrap().slots.clear();
    forget_pairings().await;
    let second = attempt(&url).await;
    assert!(matches!(second, NewPairingDto::Joined { .. }), "{second:?}");
    let staged = load_staged().unwrap().unwrap();
    assert_ne!(staged.session.client_id, Uuid::from_u128(4242));
    cancel_trusted().await;
    forget_pairings().await;
    forget_pairing_identity();
    finish();
}

/// The device's own id belongs to another account: it is offered to start again as a new
/// device. The next code pairs under a new id, the start-up rules keep the question, and Yes
/// replaces the old id.
#[tokio::test]
async fn an_own_id_known_elsewhere_can_start_again_as_a_new_device() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_identity();
    forget_pairing_identity();
    let (_, old) = load_or_create_device_identity().unwrap();
    forget_pairings().await;
    relay.lock().unwrap().answers = vec![Answer::Code("device_other_account")];
    let first = attempt(&url).await;
    assert_eq!(first, NewPairingDto::OtherAccount { own_id: true });
    assert_eq!(identity_id(), Some(old), "its own id isn't touched");
    cancel_trusted().await;
    relay.lock().unwrap().slots.clear();
    forget_pairings().await;
    start_as_new_device().unwrap();
    // Saved with the id, so the choice holds across a restart.
    let saved: serde_json::Value =
        serde_json::from_str(&store_get("pairing-identity-v1").unwrap().unwrap()).unwrap();
    assert_eq!(saved["as_new_device"], true);
    let second = attempt(&url).await;
    assert!(matches!(second, NewPairingDto::Joined { .. }), "{second:?}");
    let staged = load_staged().unwrap().unwrap();
    assert_ne!(staged.session.client_id, old);
    assert!(staged.new_identity);
    assert_eq!(staged.started_with, Some(old));
    // N is signed out (the same process stands in for both computers).
    clear_session().unwrap();
    apply_start_rules();
    assert!(load_staged().unwrap().is_some(), "the starting point holds");
    answer_yes().await.unwrap();
    assert_eq!(identity_id(), Some(staged.session.client_id));
    assert!(store_get("pairing-identity-v1").unwrap().is_none());
    cancel_trusted().await;
    forget_pairings().await;
    finish();
}

// ----- What drops the id made for pairing -----

const PAIRING_ID: &str = "pairing-identity-v1";

fn has_pairing_id() -> bool {
    store_get(PAIRING_ID).unwrap().is_some()
}

/// A new account on this device drops a staged pairing, ends its sign-in and drops the id
/// made for pairing.
#[tokio::test]
async fn a_new_account_drops_the_staged_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    staged_at(&url).await;
    store_set(PAIRING_ID, "{}").unwrap();
    sync_signup(SignupArgs {
        server_url: url.clone(),
        email: "new@example.com".into(),
        password: "a long new password".into(),
    })
    .await
    .unwrap();
    settle().await;
    assert!(load_staged().unwrap().is_none());
    assert_eq!(relay.lock().unwrap().signed_out, ["n-refresh"]);
    assert!(!has_pairing_id());
    finish();
}

/// A device that has its own id drops one made for an earlier attempt, and pairs as itself.
#[tokio::test]
async fn the_own_id_drops_one_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    trusted_at(&url);
    forget_identity();
    let (_, own) = load_or_create_device_identity().unwrap();
    store_set(PAIRING_ID, "{}").unwrap();
    forget_pairings().await;
    let staged = attempt(&url).await;
    assert!(matches!(staged, NewPairingDto::Joined { .. }), "{staged:?}");
    assert!(!has_pairing_id());
    let r = load_staged().unwrap().unwrap();
    assert!(!r.new_identity);
    assert_eq!(r.session.client_id, own);
    cancel_trusted().await;
    forget_pairings().await;
    finish();
}

/// A password sign-in drops the id made for pairing, with or without a staged record.
#[tokio::test]
async fn a_sign_in_drops_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, relay) = serve(relay_with_list());
    let (_, t) = staged_at(&url).await;
    store_set(PAIRING_ID, "{}").unwrap();
    let list = relay.lock().unwrap().list.clone().unwrap().0;
    saved_list::store_signed_in(&t, &list, false).unwrap();
    settle().await;
    assert!(!has_pairing_id());
    // Nothing staged now: a later sign-in still drops one.
    store_set(PAIRING_ID, "{}").unwrap();
    saved_list::store_signed_in(&t, &list, false).unwrap();
    assert!(!has_pairing_id());
    finish();
}

/// At start, a waiting record keeps the id made for pairing; a record dropped after 30 days
/// takes it with it.
#[tokio::test]
async fn at_start_a_dropped_record_drops_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    staged_at(&url).await;
    store_set(PAIRING_ID, "{}").unwrap();
    apply_start_rules();
    assert!(load_staged().unwrap().is_some());
    assert!(has_pairing_id(), "kept while the question waits");
    let mut r = load_staged().unwrap().unwrap();
    r.renewed_at -= 31 * 24 * 60 * 60;
    write_staged(&r).unwrap();
    apply_start_rules();
    assert!(load_staged().unwrap().is_none());
    assert!(!has_pairing_id());
    finish();
}

/// At start, an unreadable record goes, and so does the id made for pairing.
#[tokio::test]
async fn at_start_an_unreadable_record_drops_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    write_unreadable_staged();
    store_set(PAIRING_ID, "{}").unwrap();
    apply_start_rules();
    assert!(!has_pairing_id());
    finish();
}

/// With no record, start keeps the id made for an attempt that stopped before staging.
#[tokio::test]
async fn at_start_no_record_keeps_the_id_made_for_pairing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let _ = delete_staged();
    store_set(PAIRING_ID, "{}").unwrap();
    apply_start_rules();
    assert!(has_pairing_id());
    forget_pairing_identity();
    finish();
}

/// Yes moves the anchor before it publishes: stopped in between, the anchor is forward and
/// nothing is published.
#[tokio::test]
async fn yes_moves_the_anchor_before_publishing() {
    let _slot = tests::SESSION_SLOT.lock().await;
    let (url, _relay) = serve(relay_with_list());
    staged_at(&url).await;
    saved_list::clear_account_anchor(&url, EMAIL).unwrap();
    fail_at(Some("publish"));
    let yes = answer_yes().await;
    fail_at(None);
    assert_eq!(yes, Err(YesStopped::PairAgain));
    assert!(load_session().unwrap().is_none(), "not published");
    let anchor = saved_list::load_account_anchor(&url, EMAIL).unwrap();
    assert_eq!(anchor.map(|a| a.roster_counter), Some(5));
    finish();
}

/// The staged record has a file of its own, next to the session's: a write to the session's file
/// would replace the sign-in.
#[test]
fn the_staged_file_is_next_to_the_sessions() {
    let session = super::super::session_enc_path().unwrap();
    let staged = (PAIRING.staged_path)().unwrap();
    assert_ne!(staged, session);
    assert_eq!(staged, session.parent().unwrap().join("pairing-staged.enc"));
}

/// The app ends at each point of N's side and starts again. Once the record is staged, the
/// question waits. Before that nothing is left but the id made for pairing: the same code is
/// refused, and a new one pairs with that id, so the list has one entry.
#[tokio::test]
async fn the_app_can_end_at_any_point_and_pair_again() {
    let _slot = tests::SESSION_SLOT.lock().await;
    for at in 1..=9u8 {
        let (url, relay) = serve(relay_with_list());
        trusted_at(&url);
        forget_identity();
        forget_pairing_identity();
        forget_pairings().await;
        ENDED.store(false, Ordering::SeqCst);
        END_AT.store(at, Ordering::SeqCst);
        let address = pc::RelayAddress::from_saved(&url).unwrap();
        let TrustedPairingDto::Showing { code, .. } = start_trusted_at(address).await.unwrap()
        else {
            panic!("no code")
        };
        let mut t = load_session().unwrap().unwrap();
        clear_session().unwrap();
        read_code(&code).await.unwrap();
        accept_relay().await.unwrap();
        if at >= 5 {
            let NewPairingDto::Showing { number, .. } =
                wait_new(|s| matches!(s, NewPairingDto::Showing { .. })).await
            else {
                unreachable!()
            };
            store_session(&t).unwrap();
            wait_trusted(|s| matches!(s, TrustedPairingDto::Comparing)).await;
            compare_number(&number).await.unwrap();
            let (sid, key, _) = awaiting_identity().await.unwrap();
            add_device(IdentityChecked::for_test(sid, key))
                .await
                .unwrap();
        }
        for _ in 0..400 {
            if ENDED.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(ENDED.load(Ordering::SeqCst), "{at}: not reached");
        END_AT.store(0, Ordering::SeqCst);
        if at >= 5 {
            t = load_session().unwrap().unwrap();
        }

        // The next start, signed out.
        forget_new().await;
        clear_session().unwrap();
        reset_cache_for_test();
        apply_start_rules();
        settle().await;
        assert_eq!(staged_question().unwrap().is_some(), at >= 8, "{at}");
        assert!(load_session().unwrap().is_none(), "{at}");
        assert_eq!(identity_id(), None, "{at}");
        let made: serde_json::Value =
            serde_json::from_str(&store_get("pairing-identity-v1").unwrap().unwrap()).unwrap();
        {
            let r = relay.lock().unwrap();
            assert_eq!(r.finishes, usize::from(at >= 6), "{at}: sign-ins");
            assert!(r.signed_out.is_empty(), "{at}");
            assert_eq!(r.slots.contains_key(&6), at == 9, "{at}: M6");
        }
        let refused = read_code(&code).await.unwrap_err();
        let why = if at >= 8 {
            "Answer the question"
        } else {
            "used already"
        };
        assert!(refused.contains(why), "{at}: {refused}");

        if at < 8 {
            store_session(&t).unwrap();
            cancel_trusted().await;
            relay.lock().unwrap().slots.clear();
            forget_pairings().await;
            let second = attempt(&url).await;
            assert!(
                matches!(second, NewPairingDto::Joined { .. }),
                "{at}: {second:?}"
            );
            clear_session().unwrap();
        }
        let id = load_staged().unwrap().unwrap().session.client_id;
        assert_eq!(made["client_id"], id.to_string(), "{at}: the same id");
        let list = relay.lock().unwrap().list.clone().unwrap().0;
        assert_eq!(list.devices.len(), 2, "{at}: one entry for it");
        answer_yes().await.unwrap();
        assert_eq!(load_session().unwrap().unwrap().client_id, id);
        cancel_trusted().await;
        forget_pairings().await;
        finish();
    }
}

// ----- Where the enrolled set is saved (PD1) -----

mod enrolled_set {
    use super::super::super::pairing_check::platform::{FakeReader, READER};
    use super::*;

    const SET: &[u8] = b"enrolled at sign-in";
    const ENTRY: &str = "biometric-set-v1";

    fn reader_with_set() {
        *READER.lock().unwrap() = Some(FakeReader {
            set: Some(SET.to_vec()),
            matches: true,
            ..Default::default()
        });
    }

    fn clear() {
        *READER.lock().unwrap() = None;
        let _ = store_delete(ENTRY, DELETE_REASON_SIGN_OUT);
    }

    /// Yes on a paired device saves the set enrolled then.
    #[tokio::test]
    async fn yes_saves_the_enrolled_set() {
        let _slot = tests::SESSION_SLOT.lock().await;
        let (url, _relay) = serve(relay_with_list());
        staged_at(&url).await;
        clear();
        reader_with_set();
        answer_yes().await.unwrap();
        assert!(store_get(ENTRY).unwrap().is_some());
        clear();
        forget_pairings().await;
        finish();
    }

    /// A new account saves the set: its password was typed here.
    #[tokio::test]
    async fn a_new_account_saves_the_enrolled_set() {
        let _slot = tests::SESSION_SLOT.lock().await;
        let (url, _relay) = serve(relay_with_list());
        clear();
        reader_with_set();
        sync_signup(SignupArgs {
            server_url: url.clone(),
            email: "new@example.com".into(),
            password: "a long new password".into(),
        })
        .await
        .unwrap();
        assert!(store_get(ENTRY).unwrap().is_some());
        clear();
        finish();
    }

    /// A sign-in that takes a list the person accepted saves the set too.
    #[tokio::test]
    async fn an_accepted_list_sign_in_saves_the_enrolled_set() {
        let _slot = tests::SESSION_SLOT.lock().await;
        let (url, relay) = serve(relay_with_list());
        let (_, t) = staged_at(&url).await;
        let mut anchor = saved_list::load_account_anchor(&url, EMAIL)
            .unwrap()
            .unwrap();
        anchor.roster_counter = 9;
        saved_list::store_account_anchor(&url, EMAIL, &anchor).unwrap();
        let list = relay.lock().unwrap().list.clone().unwrap().0;
        clear();
        reader_with_set();
        assert!(saved_list::store_signed_in(&t, &list, false).is_err());
        assert!(
            store_get(ENTRY).unwrap().is_none(),
            "a refused sign-in saves nothing"
        );
        saved_list::accept_refused_list(false).unwrap();
        saved_list::store_signed_in(&t, &list, false).unwrap();
        assert!(store_get(ENTRY).unwrap().is_some());
        clear();
        settle().await;
        finish();
    }
}
