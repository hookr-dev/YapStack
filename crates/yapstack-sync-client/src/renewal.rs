// SPDX-License-Identifier: AGPL-3.0-only
//! Renewing the sign-in: one request at a time, a lost answer asked for again, and whether a
//! token has run out by the relay's clock.

#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::Ordering;
use std::time::Duration;
#[cfg(not(unix))]
use std::{sync::OnceLock, time::Instant};

use base64::Engine as _;
use uuid::Uuid;
use yapstack_common::auth::{DevicesResponse, TokenResponse};

use crate::cache::{load_session, update_session};
use crate::relay::*;
use crate::secrets::SessionStore;
use crate::types::{same_account, Session};

/// What renewing needs from the app.
pub struct RenewalHost<S, F> {
    pub store: S,
    /// How long one request may take: [`RENEWAL_TIMEOUT`], except in an app's own tests.
    pub timeout: Duration,
    /// The relay refused a renewal of this sign-in with this body.
    pub on_refused: F,
}

pub const RENEWAL_TIMEOUT: Duration = Duration::from_secs(30);

/// The `exp` (unix seconds) claim of a JWT, decoded WITHOUT verifying the signature.
/// This is only used to schedule a proactive refresh (A5) — a scheduling hint, not a
/// trust decision — so an unverified read of the public claim is acceptable client-side.
/// Returns `None` if the token is not a well-formed JWT with a numeric `exp`.
fn jwt_exp_unverified(token: &str) -> Option<i64> {
    let payload_b64 = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload_b64)
        .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    v.get("exp")?.as_i64()
}

/// True if the access token is expired or within `skew` seconds of expiry (so the drain
/// should refresh proactively rather than eat a first-cycle 401).
pub fn access_token_stale(token: &str, skew_secs: i64) -> bool {
    match jwt_exp_unverified(token) {
        Some(exp) => chrono::Utc::now().timestamp() + skew_secs >= exp,
        None => false, // unknown shape → let the 401 path handle it.
    }
}

/// A fresh access token, from the persisted refresh token (Bug A). On failure returns a typed
/// [`RefreshFailure`] so the caller distinguishes a REJECTED token (sign out) from an
/// UNREACHABLE relay (retry).
///
/// If the reply to an earlier renewal was lost, the relay answers with what it sent then
/// (SYNC_SPEC §5.8), and hours later that access token has run out. Then this renews once more,
/// so no caller takes the expired token for the end of the sign-in. Only once: a relay that
/// keeps sending expired tokens is not asked again and again.
pub async fn refresh_access_token(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<String, RefreshFailure> {
    let _one_at_a_time = RENEWING.lock().await;
    Ok(renew(app).await?.0)
}

/// One renewal at a time: a spent refresh token that comes back can make the relay end the
/// session. Everyone who needs a fresh token waits behind the one request.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// An access token to use instead of `old`, and whether it was renewed for this. The status poll
/// and the drain hold the same token when it runs out, so the second one gets what the first one
/// saved. A saved token can have run out as well, so the caller asks again until it was renewed:
/// only a refusal of a renewed token that is in date, by the [`Lifetime`] it comes with, is final.
pub async fn token_instead_of(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    old: &str,
) -> Result<(String, Option<Lifetime>), RefreshFailure> {
    let _one_at_a_time = RENEWING.lock().await;
    let saved = load_session(&app.store).map_err(RefreshFailure::Transient)?;
    match saved {
        Some(s) if !s.bearer.is_empty() && s.bearer != old => Ok((s.bearer, None)),
        _ => renew(app)
            .await
            .map(|(access, lifetime)| (access, Some(lifetime))),
    }
}

/// When a renewed access token runs out, by [`since_boot`]. `None` if the relay's answer didn't
/// say: then the token counts as in date, so a refusal of it is final.
#[derive(Clone, Copy)]
pub struct Lifetime(Option<Duration>);

impl Lifetime {
    /// The relay takes a token for another minute, so one refused for its age is always past this.
    pub fn ran_out(self) -> bool {
        self.0.is_some_and(|end| since_boot() >= end)
    }
}

/// A clock that nobody sets and that runs on while the computer sleeps. `Instant` stops during
/// sleep on macOS and Linux, but not on Windows.
fn since_boot() -> Duration {
    #[cfg(unix)]
    let now = {
        #[cfg(target_vendor = "apple")]
        const CLOCK: libc::clockid_t = libc::CLOCK_MONOTONIC_RAW;
        #[cfg(not(target_vendor = "apple"))]
        const CLOCK: libc::clockid_t = libc::CLOCK_BOOTTIME;
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `t` is a valid timespec to write to. The clock exists on every system the app
        // runs on; if the call failed, `t` would stay 0 and every token would count as in date.
        unsafe { libc::clock_gettime(CLOCK, &mut t) };
        Duration::new(t.tv_sec.unsigned_abs(), t.tv_nsec as u32)
    };
    #[cfg(not(unix))]
    let now = {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    };
    #[cfg(any(test, feature = "test-support"))]
    let now = now + Duration::from_secs(TEST_CLOCK_AHEAD.load(Ordering::SeqCst));
    now
}

/// How far a test has moved [`since_boot`], in seconds.
#[cfg(any(test, feature = "test-support"))]
pub static TEST_CLOCK_AHEAD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Renewed tokens in a row that ran out before the relay took one for anything. A long cycle or
/// a sleep explains one; a relay that refuses them all must not be asked for ever.
#[derive(Default)]
pub struct RanOutInARow(u32);

impl RanOutInARow {
    const MAX: u32 = 3;

    /// Another one ran out. Whether to renew again; `worked` if it moved the sync on first.
    pub fn renew_again(&mut self, worked: bool) -> bool {
        self.0 = if worked { 1 } else { self.0 + 1 };
        self.0 < Self::MAX
    }
}

/// [`refresh_access_token`] for a caller that holds [`RENEWING`].
async fn renew(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<(String, Lifetime), RefreshFailure> {
    let (access, lifetime, ran_out) = renew_once(app).await?;
    if !ran_out {
        return Ok((access, lifetime));
    }
    tracing::info!("sync: that was the answer to an earlier renewal; renewing again");
    let (access, lifetime, _) = renew_once(app).await?;
    Ok((access, lifetime))
}

/// One `POST /auth/refresh`: the access token, how long it lasts, and whether it had already run
/// out when the relay sent it. The ROTATED pair (new access + new refresh) is persisted to the
/// store AND the in-memory cache BEFORE it returns: rotation spends the old refresh token, so
/// losing the new one could lock the account out. NEVER logs any token.
async fn renew_once(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
) -> Result<(String, Lifetime, bool), RefreshFailure> {
    let session = load_session(&app.store)
        .map_err(RefreshFailure::Transient)?
        .ok_or_else(|| RefreshFailure::Rejected("not signed in".to_string()))?;
    let refresh_token = session.refresh_token.clone().ok_or_else(|| {
        RefreshFailure::Rejected("no refresh token on this session — sign in again".to_string())
    })?;
    let url = format!("{}/auth/refresh", base_url(&session.server_url));
    let resp = post_refresh(&url, refresh_token.clone(), app.timeout).await?;
    let received = since_boot();
    match classify_refresh_status(resp.status()) {
        // A declined request is refused with its own code (§15.10).
        Some(RefreshFailure::Rejected(reason)) => {
            (app.on_refused)(&session, &resp.text().await.unwrap_or_default());
            Err(RefreshFailure::Rejected(reason))
        }
        // Clean status — decode the rotated pair and persist it before handing back the access
        // token (persist-before-use: rotation already spent the presented refresh token).
        None => {
            let relay_time = relay_time(resp.headers());
            let tokens: TokenResponse = resp
                .json()
                .await
                .map_err(|e| RefreshFailure::Transient(e.to_string()))?;
            let access = tokens.access_token.clone();
            // Merged, so that signing out or in again meanwhile isn't undone.
            let stored = update_session(&app.store, |s| {
                if s.refresh_token == Some(refresh_token) {
                    s.bearer = tokens.access_token;
                    s.refresh_token = Some(tokens.refresh_token);
                }
            })
            .map_err(RefreshFailure::Transient)?;
            if stored.bearer != access {
                return Err(RefreshFailure::Transient(
                    "the sign-in changed meanwhile".to_string(),
                ));
            }
            // A minute early: it has to last for the work that follows.
            let left = |now: i64| Some(jwt_exp_unverified(&access)?.saturating_sub(now));
            let ran_out = left(relay_time.unwrap_or_else(|| chrono::Utc::now().timestamp()))
                .is_some_and(|secs| secs <= 60);
            // Only by the relay's clock: with ours, a wrong clock would decide.
            let lifetime = Lifetime(relay_time.and_then(left).and_then(|secs| {
                received.checked_add(Duration::from_secs(secs.max(0).unsigned_abs()))
            }));
            Ok((access, lifetime, ran_out))
        }
        Some(fail) => Err(fail),
    }
}

/// The time by the relay that sent this answer, because this computer's clock may be wrong.
fn relay_time(headers: &reqwest::header::HeaderMap) -> Option<i64> {
    headers
        .get(reqwest::header::DATE)
        .and_then(|d| d.to_str().ok())
        .and_then(|d| chrono::DateTime::parse_from_rfc2822(d).ok())
        .map(|d| d.timestamp())
}

/// Strip the spent credentials (access + refresh tokens) from a session while KEEPING
/// everything else — email, server URL, vault handle, `sync_enabled`, device identity. Pure:
/// the caller persists the result. This is what makes a terminal refresh failure recoverable
/// WITHOUT a full sign-out: the session record survives so `sync_status` still surfaces the
/// AuthExpired ("sign in again") state, but the already-spent refresh token is gone, so the
/// next boot presents NO refresh token (an immediate local error) instead of re-presenting the
/// rotated one to the relay's reuse detector.
pub fn invalidate_session_credentials(mut s: Session) -> Session {
    s.bearer = String::new();
    s.refresh_token = None;
    s
}

/// Whether a fresh sign-in keeps sync on: it was on for this account and device, and the
/// device is still in the signed roster. `sync_enabled = false` here would turn sync off for
/// everyone whose sign-in expired, which a password change on another device also causes.
pub fn keeps_sync_on(
    prior: Option<&Session>,
    tenant_id: Uuid,
    client_id: Uuid,
    active: bool,
) -> bool {
    active
        && prior
            .is_some_and(|s| s.sync_enabled && s.tenant_id == tenant_id && s.client_id == client_id)
}

/// The relay won't renew the sign-in. The status shows it as the `auth_expired` phase.
pub const SIGN_IN_EXPIRED: &str = "Your sign-in expired. Sign in again.";

/// [`http_get_devices`], renewing the sign-in if it expired. That happens every 15 minutes, so
/// only a refused renewal, or a refusal after it, is worth showing.
pub async fn devices_renewing(
    app: &RenewalHost<impl SessionStore, impl Fn(&Session, &str)>,
    session: &Session,
) -> Result<DevicesResponse, String> {
    let mut session = session.clone();
    let mut renewed = None;
    loop {
        let devices = http_get_devices(&session).await;
        let refused = matches!(&devices, Err(e) if e.starts_with("relay error 401"));
        if renewed.is_some() || !refused {
            return devices;
        }
        (session.bearer, renewed) =
            token_instead_of(app, &session.bearer)
                .await
                .map_err(|e| match e {
                    RefreshFailure::Rejected(_) => SIGN_IN_EXPIRED.to_string(),
                    RefreshFailure::Network(e) | RefreshFailure::Transient(e) => e,
                })?;
        // Someone may have signed in elsewhere while this waited. That token is only for the
        // relay it came from.
        let stayed = |s: Session| same_account(&s, &session) && s.server_url == session.server_url;
        if !load_session(&app.store)?.is_some_and(stayed) {
            return Err("the sign-in changed meanwhile".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::B64;

    #[test]
    fn invalidate_session_credentials_drops_tokens_keeps_identity() {
        // R3 (HIGH): a terminal refresh failure strips ONLY the spent tokens — the session
        // record (so the AuthExpired "sign in again" surface still renders) and the device
        // identity (T019) survive, and the next boot presents NO refresh token.
        let s = Session {
            server_url: "https://relay.test".into(),
            email: "a@b.com".into(),
            vault_key_b64: B64.encode([1u8; 32]),
            epoch: 4,
            tenant_id: Uuid::from_u128(9),
            bearer: "access-token".into(),
            refresh_token: Some("refresh-token".into()),
            device_fingerprint: Some("FFFFGGGGHHHHJJJJ".into()),
            sync_enabled: true,
            client_id: Uuid::from_u128(1234),
            device_sk_b64: B64.encode([7u8; 32]),
            salt_enc_b64: None,
            roster_counter: 2,
            roster_fingerprint: None,
            keyring_b64: None,
        };
        let stripped = invalidate_session_credentials(s);
        assert!(stripped.bearer.is_empty(), "spent access token dropped");
        assert!(
            stripped.refresh_token.is_none(),
            "spent refresh token dropped"
        );
        // Everything else preserved so the session still surfaces AuthExpired, not signed-out.
        assert_eq!(stripped.email, "a@b.com");
        assert_eq!(stripped.client_id, Uuid::from_u128(1234));
        assert_eq!(stripped.device_sk_b64, B64.encode([7u8; 32]));
        assert!(stripped.sync_enabled);
        assert_eq!(stripped.vault_key_b64, B64.encode([1u8; 32]));

        // Signing in again keeps sync on only for the same account and an approved device.
        let (tenant, client) = (stripped.tenant_id, stripped.client_id);
        assert!(keeps_sync_on(Some(&stripped), tenant, client, true));
        assert!(!keeps_sync_on(Some(&stripped), tenant, client, false));
        assert!(!keeps_sync_on(
            Some(&stripped),
            Uuid::from_u128(10),
            client,
            true
        ));
        assert!(!keeps_sync_on(None, tenant, client, true));
        let mut off = stripped;
        off.sync_enabled = false;
        assert!(!keeps_sync_on(Some(&off), tenant, client, true));
    }

    /// A first sync of many hours outlasts any number of tokens, as long as each one moves
    /// it on.
    #[test]
    fn only_tokens_that_did_nothing_count_against_the_sign_in() {
        let mut row = RanOutInARow::default();
        assert!((0..50).all(|_| row.renew_again(true)));
        assert!(row.renew_again(false));
        assert!(!row.renew_again(false));
    }
}
