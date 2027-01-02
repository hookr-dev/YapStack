// SPDX-License-Identifier: AGPL-3.0-only
//! Comparing this device's key with the account's before the sync lanes send anything
//! (CRYPTO_SPEC §16.9).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use yapstack_sync::crypto::ChangesetCipher;
use yapstack_sync::transport::HttpTransport;
use zeroize::Zeroizing;

use crate::cache::{cred_cache, load_session};
use crate::key_follow::{FollowError, Followed, NoAnswer};
use crate::key_stop::key_stop;
use crate::removed::{check_if_removed, REMOVED};
use crate::renewal::{token_instead_of, Lifetime, RanOutInARow, RenewalHost};
use crate::saved_list::{follow_with_saved_lists, save_followed_list, CHANGED_MEANWHILE};
use crate::secrets::SessionStore;
use crate::status::{retryable_refresh_health, DrainHealth, PubCell, DRAIN_HEALTH};
use crate::types::Session;
use crate::wake::{drain_wake, DRAIN_INTERVAL};

/// Whether the running sync loop has compared this device's key with the account's.
pub(crate) static KEY_CHECKED: PubCell<bool> = PubCell::new();

/// Something says that the account has another key than the loop uses.
static CHECK_AGAIN: AtomicBool = AtomicBool::new(false);

/// Whether the lanes may send. The loop asks first, and any part of the app can find out that
/// this device can't go on with the account's key.
pub fn key_lets_lanes_run() -> bool {
    KEY_CHECKED.get() && !CHECK_AGAIN.load(Ordering::SeqCst) && key_stop().is_none()
}

/// Make the sync loop compare the keys before it goes on.
pub(crate) fn check_key_again() {
    CHECK_AGAIN.store(true, Ordering::SeqCst);
}

/// The relay refused a recording for its key's number. The sync loop compares the keys at once,
/// and no lane sends before that.
pub fn key_was_refused() {
    check_key_again();
    drain_wake().notify_one();
}

/// How many checks of the key the sync loop has finished.
static CHECKS: LazyLock<watch::Sender<u64>> = LazyLock::new(Default::default);

/// When [`keys_compared_again`] last asked, and how many checks were finished then.
static ASKED_AGAIN: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

/// How soon [`keys_compared_again`] asks the relay once more. The loop itself notices most changes.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(60);

pub(crate) fn forget_last_question() {
    *ASKED_AGAIN.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// A recording was sealed with a key this device doesn't have. Have the sync loop compare the
/// keys, and return once it has, or after the time in which it asks again after a failed pull.
/// Recordings that miss a key together wait for one comparison. Returns at once while sync is
/// stopped for its key or the relay can't be reached.
pub async fn keys_compared_again() {
    let health = DRAIN_HEALTH.get();
    let no_answer = matches!(
        health,
        DrainHealth::Unreachable(_) | DrainHealth::AuthExpired
    );
    if key_stop().is_some() || REMOVED.get() || no_answer {
        return;
    }
    let mut checks = CHECKS.subscribe();
    let (asked, before) = {
        let mut last = ASKED_AGAIN.lock().unwrap_or_else(|e| e.into_inner());
        let recent = last.filter(|(asked, _)| asked.elapsed() < ASK_AGAIN_AFTER);
        *last.insert(recent.unwrap_or_else(|| {
            let now = (Instant::now(), *checks.borrow());
            key_was_refused();
            now
        }))
    };
    let limit = DRAIN_INTERVAL.saturating_sub(asked.elapsed());
    let _ = tokio::time::timeout(limit, checks.wait_for(|n| *n > before)).await;
}

/// The key the loop seals and opens with, from its latest check.
pub(crate) struct KeyInUse {
    pub(crate) cipher: ChangesetCipher,
    vault_key_b64: Zeroizing<String>,
}

impl KeyInUse {
    /// Whether the loop may go on with it. Not while sync is stopped, when something says that the
    /// account has another key, or when a command followed a change meanwhile.
    pub(crate) fn still_good(&self) -> bool {
        let cache = cred_cache().read().unwrap_or_else(|e| e.into_inner());
        let same = cache.session.as_ref().is_none_or(|s| {
            s.epoch == self.cipher.epoch() && s.vault_key_b64 == *self.vault_key_b64
        });
        same && !CHECK_AGAIN.load(Ordering::SeqCst) && key_stop().is_none()
    }
}

/// The most a relay can make the loop wait with `Retry-After`.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

pub(crate) enum KeyCheck {
    /// The device has the account's key. What to seal and open with, and how long the token lasts
    /// if it was renewed for this.
    Ready(KeyInUse, Option<Lifetime>),
    /// It can't go on with the account's key. [`key_stop`] says why.
    Stopped,
    /// It isn't known yet. The health to show, and how long to wait if the relay said so.
    NotYet(DrainHealth, Option<Duration>),
    /// The sign-in is over.
    SignInEnded(String),
}

impl KeyCheck {
    fn failed(why: impl Into<String>) -> Self {
        Self::NotYet(DrainHealth::Failing(why.into()), None)
    }
}

/// Ask for the account's key, and take it if it changed. A renewed access token goes to
/// `transport` too. `ran_out_in_a_row` counts on into the cycles, so that a relay that refuses
/// every token is asked no more often because of this.
///
/// Only a key that isn't the account's stops sync. If the key is right and the relay's list is
/// older than the saved one, as after a restored backup, sync goes on and repairs the relay.
pub(crate) async fn check_key(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    transport: &HttpTransport,
    ran_out_in_a_row: &mut RanOutInARow,
) -> KeyCheck {
    let checked = compare_keys(app, transport, ran_out_in_a_row).await;
    CHECKS.send_modify(|n| *n += 1);
    checked
}

async fn compare_keys(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    transport: &HttpTransport,
    ran_out_in_a_row: &mut RanOutInARow,
) -> KeyCheck {
    let mut renewed: Option<Lifetime> = None;
    CHECK_AGAIN.store(false, Ordering::SeqCst);
    loop {
        let signed_in = match load_session(&app.store) {
            Ok(Some(s)) => s,
            Ok(None) => return KeyCheck::failed("not signed in"),
            Err(e) => return KeyCheck::failed(e),
        };
        let (cipher, vault_key_b64) = match follow_with_saved_lists(&app.store).await {
            Ok(followed) => {
                let key = (followed.cipher(), followed.session().vault_key_b64.clone());
                if let Followed::Current(mut s, list) | Followed::Changed(mut s, list) = followed {
                    match save_followed_list(&app.store, &mut s, &list) {
                        Err(e) if e == CHANGED_MEANWHILE => return KeyCheck::failed(e),
                        Err(e) => tracing::warn!("sync: couldn't save the device list: {e}"),
                        Ok(()) => {}
                    }
                }
                key
            }
            // Stopped if the key doesn't fit. Anything else wrong with the list stops no note.
            Err(FollowError::NoChange(e)) => {
                tracing::warn!("sync: the device list doesn't fit the account: {e:?}");
                (signed_in.cipher(), signed_in.vault_key_b64.clone())
            }
            Err(e @ (FollowError::RelayWentBack { .. } | FollowError::Refused(_))) => {
                tracing::warn!("sync: this device can't take the account's key: {e:?}");
                return KeyCheck::Stopped;
            }
            Err(FollowError::Unauthorized) => match renewed {
                None => match token_instead_of(app, &signed_in.bearer).await {
                    Ok((token, lifetime)) => {
                        transport.set_bearer(&token);
                        renewed = lifetime;
                        continue;
                    }
                    Err(e) => {
                        return match retryable_refresh_health(&e) {
                            Some(health) => KeyCheck::NotYet(health, None),
                            None => KeyCheck::SignInEnded(format!("{e:?}")),
                        }
                    }
                },
                Some(lifetime) if lifetime.ran_out() && ran_out_in_a_row.renew_again(false) => {
                    renewed = None;
                    continue;
                }
                Some(_) => return KeyCheck::SignInEnded("a renewed token was refused".into()),
            },
            Err(FollowError::NotAllowed) => {
                if let Err(e) = check_if_removed(app).await {
                    tracing::debug!("sync drain: device list: {e}");
                }
                return KeyCheck::failed("relay error 403: forbidden");
            }
            Err(FollowError::TryLater(NoAnswer {
                why,
                unreachable,
                wait,
            })) => {
                let health = if unreachable {
                    DrainHealth::Unreachable(why)
                } else {
                    DrainHealth::Failing(why)
                };
                return KeyCheck::NotYet(health, wait.map(|w| w.min(LONGEST_WAIT)));
            }
            Err(FollowError::NotSignedIn) => return KeyCheck::failed("not signed in"),
            Err(FollowError::Storage(e)) => return KeyCheck::failed(e),
        };
        return match cipher {
            _ if key_stop().is_some() => KeyCheck::Stopped,
            Ok(cipher) => {
                let vault_key_b64 = Zeroizing::new(vault_key_b64);
                KeyCheck::Ready(
                    KeyInUse {
                        cipher,
                        vault_key_b64,
                    },
                    renewed,
                )
            }
            Err(e) => KeyCheck::failed(e),
        };
    }
}

/// Wait before asking again: as long as the relay said, and otherwise as after a pull that failed.
pub(crate) async fn wait_to_ask(asked: Option<Duration>, stop: &AtomicBool) {
    let until = tokio::time::Instant::now() + asked.unwrap_or(DRAIN_INTERVAL);
    loop {
        tokio::select! {
            () = drain_wake().notified() => {}
            () = tokio::time::sleep_until(until) => return,
        }
        if asked.is_none() || stop.load(Ordering::SeqCst) {
            return;
        }
    }
}

/// Keep the drain still while sync is stopped. Returns when something ended that, when it's time
/// to ask the relay again, or when the loop has something else to do.
pub(crate) async fn hold_while_stopped(recheck_every: Duration, stop: &AtomicBool) {
    let recheck = tokio::time::Instant::now() + recheck_every;
    while key_stop().is_some() && !REMOVED.get() && !stop.load(Ordering::SeqCst) {
        tokio::select! {
            () = drain_wake().notified() => {}
            () = tokio::time::sleep_until(recheck) => return,
        }
    }
}
