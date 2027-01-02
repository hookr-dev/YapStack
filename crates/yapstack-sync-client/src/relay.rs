// SPDX-License-Identifier: AGPL-3.0-only
//! Requests to the relay, and what its answers mean.

use std::time::Duration;

use base64::Engine as _;
use yapstack_common::auth::{
    ChangePasswordRequest, DevicesResponse, PasswordCheckRequest, PasswordCheckResponse,
    RefreshRequest, RosterFetchResponse, RosterUploadRequest, RosterUploadResponse,
};

use yapstack_crypto::roster::{self, SignedRoster};

use crate::device_list::sha256_fingerprint;
use crate::keys::PasswordRefused;
use crate::types::Session;
use crate::B64;

/// Why a token refresh failed — the distinction that decides whether the drain SIGNS OUT or
/// merely RETRIES. Conflating these is the R3 HIGH bug: a spent refresh token (crash-window
/// lockout) must sign out, but a momentary relay outage must NOT.
#[derive(Debug)]
pub enum RefreshFailure {
    /// The relay REJECTED the refresh token (HTTP 401) — or there is no refresh token to
    /// present. This is TERMINAL for the session: rotation already spent the old token, and
    /// the relay's reuse detection (server `auth.rs` `refresh()`: a rotated/revoked token
    /// re-presented → the WHOLE token family is revoked → 401) means no retry can ever
    /// recover it. Only a fresh sign-in does. Carries no token material.
    Rejected(String),
    /// The relay was UNREACHABLE (reqwest `is_connect()` / `is_timeout()`). The refresh token
    /// is STILL VALID — this is a connectivity blip, not auth expiry. Retry next cycle; NEVER
    /// sign out. Surfaced as the amber "can't reach relay" state.
    Network(String),
    /// Any other transient failure (5xx, body decode, a local store error). The refresh token
    /// is presumed still valid; retry next cycle. Surfaced as the "sync error" state.
    Transient(String),
}

/// The client for requests the sync loop, Turn off sync and the status poll wait on: the
/// transport's connect and read limits, so a relay that stops answering can't hold them.
pub(crate) fn relay_client() -> reqwest::Client {
    yapstack_sync::transport::client_with_limits(relay_limits())
}

#[cfg(not(test))]
fn relay_limits() -> yapstack_sync::transport::Timeouts {
    yapstack_sync::transport::Timeouts::default()
}

#[cfg(test)]
thread_local! {
    /// Shorter limits for a test on this thread.
    static TEST_RELAY_LIMITS: std::cell::Cell<Option<yapstack_sync::transport::Timeouts>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn relay_limits() -> yapstack_sync::transport::Timeouts {
    TEST_RELAY_LIMITS
        .with(std::cell::Cell::get)
        .unwrap_or_default()
}

/// The SSE wakeup stream, limited: a stream gone silent (no keep-alive within the read limit)
/// ends, and the lane reconnects instead of waiting on it forever.
pub async fn subscribe_wakeups(
    server_url: &str,
    bearer: &str,
    on_wake: impl FnMut(i64),
) -> Result<(), yapstack_sync::SyncError> {
    yapstack_sync::transport::stream_wakeups(&relay_client(), server_url, bearer, on_wake).await
}

/// Send `POST /auth/refresh`, limited so a relay that stops answering doesn't hold the drain.
/// `timeout` also bounds the whole request, since everyone who needs a fresh token waits on it.
pub async fn post_refresh(
    url: &str,
    refresh_token: String,
    timeout: Duration,
) -> Result<reqwest::Response, RefreshFailure> {
    relay_client()
        .post(url)
        .timeout(timeout)
        .json(&RefreshRequest { refresh_token })
        .send()
        .await
        // A connect/timeout failure means the relay is unreachable — NOT that the token is
        // bad; the classification mirrors the T025 probe / transport layer (no string parse).
        .map_err(|e| {
            if e.is_connect() || e.is_timeout() {
                RefreshFailure::Network(e.to_string())
            } else {
                RefreshFailure::Transient(e.to_string())
            }
        })
}

/// Classify a refresh response STATUS into the terminal-vs-transient decision (pure, so the
/// "401 ⇒ sign out, 5xx ⇒ retry" rule is unit-tested without a live relay). `None` means the
/// status is a success the caller should decode. A 401 is the relay rejecting the refresh
/// token (reuse-detection family revocation on a spent token) → [`RefreshFailure::Rejected`];
/// any other non-2xx is a server-side transient → [`RefreshFailure::Transient`].
pub fn classify_refresh_status(status: reqwest::StatusCode) -> Option<RefreshFailure> {
    if status.is_success() {
        None
    } else if status == reqwest::StatusCode::UNAUTHORIZED {
        Some(RefreshFailure::Rejected(
            "relay rejected the refresh token (401)".to_string(),
        ))
    } else {
        Some(RefreshFailure::Transient(format!(
            "relay error {}",
            status.as_u16()
        )))
    }
}

/// Canonicalize a relay base URL: lowercase the case-insensitive scheme + authority (RFC 3986)
/// and strip any trailing slash, leaving the case-sensitive path verbatim. This is the SINGLE
/// URL-normalization site — reused for request routing AND (via `anchor_account_name`) for the
/// per-account keychain anchor key, so https://SYNC.example.com and https://sync.example.com
/// resolve to ONE identity instead of silently splitting into two TOFU baselines.
pub fn base_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    match trimmed.find("://") {
        Some(sep) => {
            let scheme = &trimmed[..sep];
            let rest = &trimmed[sep + 3..];
            let (authority, path) = match rest.find('/') {
                Some(p) => (&rest[..p], &rest[p..]),
                None => (rest, ""),
            };
            format!(
                "{}://{}{}",
                scheme.to_ascii_lowercase(),
                authority.to_ascii_lowercase(),
                path
            )
        }
        None => trimmed.to_ascii_lowercase(),
    }
}

/// Send a request and decode JSON, surfacing a relay error body VERBATIM on non-2xx
/// (never auto-routed or masked — the user fixes a broken connection, per privacy posture).
pub async fn send_json<Resp: serde::de::DeserializeOwned>(
    rb: reqwest::RequestBuilder,
) -> Result<Resp, String> {
    let resp = rb.send().await.map_err(|e| e.to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(format!("relay error {}: {}", status.as_u16(), body.trim()));
    }
    resp.json::<Resp>().await.map_err(|e| e.to_string())
}

/// `GET /devices` with the session bearer (§7.5 step 3).
pub async fn http_get_devices(session: &Session) -> Result<DevicesResponse, String> {
    let url = format!("{}/devices", base_url(&session.server_url));
    // Limited: Turn off sync and the status poll wait on this.
    send_json(relay_client().get(&url).bearer_auth(&session.bearer)).await
}

/// `GET /devices/roster` with the session bearer (§7.5) — the authoritative signed roster
/// and its anti-rollback watermarks, used to re-anchor the counter before an approval.
pub async fn http_get_roster(session: &Session) -> Result<RosterFetchResponse, String> {
    let url = format!("{}/devices/roster", base_url(&session.server_url));
    send_json(
        reqwest::Client::new()
            .get(&url)
            .timeout(Duration::from_secs(30))
            .bearer_auth(&session.bearer),
    )
    .await
}

/// Outcome of a `PUT /devices/roster` attempt. `Conflict` is the §7.4 anti-rollback 409
/// (our counter was not newer than the stored one) — a re-anchor-and-retry signal, not a
/// hard error.
pub enum RosterPutOutcome {
    Ok(RosterUploadResponse),
    Conflict,
}

/// Upload the list `req`, which this device built on `base` and signed.
///
/// When no reply comes within `timeout`, the relay may have stored the list all the same. The
/// list is then read again: if it is the one in `req`, the upload worked. If it is still `base`,
/// the same upload is sent once more, which is safe because the relay takes a counter only once.
/// Any other list is another device's change, and the error of the upload stands.
pub async fn http_put_roster(
    session: &Session,
    base: &SignedRoster,
    req: &RosterUploadRequest,
    timeout: Duration,
) -> Result<RosterPutOutcome, String> {
    let mut resent = false;
    loop {
        let (answer, unclear) = match put_roster(session, req, timeout).await {
            Ok(outcome) => {
                // The first upload may have arrived after the list was read.
                let unclear = resent && matches!(outcome, RosterPutOutcome::Conflict);
                (Ok(outcome), unclear)
            }
            Err(PutError::NoReply(e)) => (Err(e), true),
            Err(PutError::Refused(e)) => (Err(e), false),
        };
        if !unclear {
            return answer;
        }
        let Ok(served) = http_get_roster(session).await else {
            return answer;
        };
        let served_fp = listed_fingerprint(&served.device_list);
        if served.signature == req.signature
            && served_fp.is_some()
            && served_fp == listed_fingerprint(&req.device_list)
        {
            tracing::info!("sync: the device list was stored, though its reply was lost");
            return Ok(RosterPutOutcome::Ok(RosterUploadResponse {
                counter: req.counter,
                vault_key_epoch: req.vault_key_epoch,
            }));
        }
        let base_fp = roster::canonical_bytes(base).ok();
        let unchanged = served_fp.is_some() && served_fp == base_fp.map(|b| sha256_fingerprint(&b));
        if resent || !unchanged {
            return answer;
        }
        resent = true;
    }
}

/// The fingerprint of the bytes a list's signature covers.
fn listed_fingerprint(device_list: &serde_json::Value) -> Option<String> {
    let list: SignedRoster = serde_json::from_value(device_list.clone()).ok()?;
    Some(sha256_fingerprint(&roster::canonical_bytes(&list).ok()?))
}

enum PutError {
    /// Nothing says whether the relay stored the list.
    NoReply(String),
    Refused(String),
}

/// `PUT /devices/roster`, distinguishing the anti-rollback 409 from other failures so the
/// caller can re-anchor and retry ONCE. Non-2xx-non-409 bodies are surfaced verbatim
/// (never auto-routed or masked, per privacy posture).
async fn put_roster(
    session: &Session,
    req: &RosterUploadRequest,
    timeout: Duration,
) -> Result<RosterPutOutcome, PutError> {
    let url = format!("{}/devices/roster", base_url(&session.server_url));
    let resp = reqwest::Client::new()
        .put(&url)
        .bearer_auth(&session.bearer)
        .timeout(timeout)
        .json(req)
        .send()
        .await
        .map_err(|e| PutError::NoReply(e.to_string()))?;
    let status = resp.status();
    if status == reqwest::StatusCode::CONFLICT {
        // An approval that names a declined request is refused with its own code (§15.10).
        // Retrying can't change that.
        let body = resp.text().await.unwrap_or_default();
        if refused_as_declined(&body) {
            return Err(PutError::Refused(DECLINED_ON_ANOTHER_DEVICE.to_string()));
        }
        return Ok(RosterPutOutcome::Conflict);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let error = format!("relay error {}: {}", status.as_u16(), body.trim());
        // Any 5xx may come from a proxy in front of the relay, which got no reply itself.
        return Err(if status.is_server_error() {
            PutError::NoReply(error)
        } else {
            PutError::Refused(error)
        });
    }
    let parsed = resp
        .json::<RosterUploadResponse>()
        .await
        .map_err(|e| PutError::NoReply(e.to_string()))?;
    Ok(RosterPutOutcome::Ok(parsed))
}

/// The relay's last word on a password change.
pub enum PasswordChange {
    Done,
    /// The current password is wrong, or the time after a recovery sign-in has passed.
    NotAuthorized,
    /// Refused for another reason: the status and the body.
    Refused(reqwest::StatusCode, String),
    /// Nothing says whether the relay stored it. The same change can be asked for again.
    NoReply,
    /// Nothing was sent: the account's password opens another key than the one held here, or its
    /// wrap doesn't open for this key's epoch.
    KeyNotHeld(PasswordRefused),
}

/// What the relay says about a password.
pub(crate) enum PasswordCheck {
    /// It is the account's, and this is the vault key wrapped with it.
    Wrap(Vec<u8>),
    Wrong,
    /// The access token isn't accepted.
    Unauthorized,
    /// This relay is too old to have the route.
    NoRoute,
    Refused(reqwest::StatusCode, String),
    NoReply,
}

/// `POST /auth/password/check` (CRYPTO_SPEC §16.6). Changes nothing.
pub(crate) async fn post_password_check(
    session: &Session,
    bearer: &str,
    auth_key: &str,
    timeout: Duration,
) -> PasswordCheck {
    let sent = relay_client()
        .post(format!(
            "{}/auth/password/check",
            base_url(&session.server_url)
        ))
        .bearer_auth(bearer)
        .timeout(timeout)
        .json(&PasswordCheckRequest {
            auth_key: auth_key.to_string(),
        })
        .send()
        .await;
    let resp = match sent {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!("sync: no reply to a password check: {e}");
            return PasswordCheck::NoReply;
        }
    };
    let status = resp.status();
    if status.is_success() {
        let wrap = resp.json::<PasswordCheckResponse>().await.ok();
        let wrap = wrap.and_then(|w| B64.decode(w.wrapped_vault_key_password).ok());
        return wrap.map_or(PasswordCheck::NoReply, PasswordCheck::Wrap);
    }
    let body = resp.text().await.unwrap_or_default();
    match (status, refusal_code(&body).as_deref()) {
        (reqwest::StatusCode::UNAUTHORIZED, _) => PasswordCheck::Unauthorized,
        (reqwest::StatusCode::FORBIDDEN, Some("wrong_password")) => PasswordCheck::Wrong,
        (reqwest::StatusCode::NOT_FOUND, None) => PasswordCheck::NoRoute,
        _ => PasswordCheck::Refused(status, body),
    }
}

pub(crate) async fn put_password(
    session: &Session,
    bearer: &str,
    change: &ChangePasswordRequest,
    timeout: Duration,
) -> PasswordChange {
    let sent = relay_client()
        .put(format!("{}/auth/password", base_url(&session.server_url)))
        .bearer_auth(bearer)
        .timeout(timeout)
        .json(change)
        .send()
        .await;
    let resp = match sent {
        Ok(resp) => resp,
        Err(e) => {
            tracing::warn!("sync: no reply to a password change: {e}");
            return PasswordChange::NoReply;
        }
    };
    match resp.status() {
        s if s.is_success() => PasswordChange::Done,
        reqwest::StatusCode::UNAUTHORIZED => PasswordChange::NotAuthorized,
        s => PasswordChange::Refused(s, resp.text().await.unwrap_or_default()),
    }
}

/// What an approval of a declined request says.
pub const DECLINED_ON_ANOTHER_DEVICE: &str =
    "It was declined on another device. To join, it has to ask again.";

/// The `code` of a relay refusal's body, if it has one.
pub fn refusal_code(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("code")?
        .as_str()
        .map(str::to_owned)
}

/// Whether a relay refusal says the request was declined.
fn refused_as_declined(body: &str) -> bool {
    refusal_code(body).as_deref() == Some("device_declined")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_follow::{fetch, FollowError};
    use uuid::Uuid;

    /// A relay that accepts and never answers holds none of the requests that use
    /// `relay_client`: the token refresh (retry next cycle, never a sign-out), the device list
    /// that Turn off sync and the status poll wait on, the account's key, and the SSE stream.
    #[test]
    fn a_silent_relay_holds_none_of_the_loops_requests() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let held: Vec<_> = listener.incoming().collect();
            drop(held);
        });
        TEST_RELAY_LIMITS.with(|l| {
            l.set(Some(yapstack_sync::transport::Timeouts {
                connect: Duration::from_millis(500),
                read: Duration::from_millis(400),
                upload_idle: Duration::from_millis(400),
            }));
        });
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let limit = Duration::from_secs(20);
        let started = std::time::Instant::now();
        rt.block_on(async {
            let url = format!("{base}/auth/refresh");
            let refresh = tokio::time::timeout(
                limit,
                post_refresh(&url, "a-refresh-token".into(), Duration::from_secs(60)),
            )
            .await
            .expect("the refresh waited without a limit");
            assert!(matches!(refresh, Err(RefreshFailure::Network(_))));

            let session = Session {
                server_url: base.clone(),
                email: "a@b.com".into(),
                vault_key_b64: String::new(),
                epoch: 0,
                tenant_id: Uuid::nil(),
                bearer: "t".into(),
                refresh_token: None,
                device_fingerprint: None,
                sync_enabled: true,
                client_id: Uuid::nil(),
                device_sk_b64: String::new(),
                salt_enc_b64: None,
                roster_counter: 0,
                roster_fingerprint: None,
                keyring_b64: None,
            };
            let devices = tokio::time::timeout(limit, http_get_devices(&session))
                .await
                .expect("the device list waited without a limit");
            assert!(devices.is_err());

            // Sync starts only after this one.
            let keys = tokio::time::timeout(limit, fetch(&session))
                .await
                .expect("the account's key waited without a limit");
            assert!(matches!(keys, Err(FollowError::TryLater(no)) if no.unreachable));

            let stream = tokio::time::timeout(limit, subscribe_wakeups(&base, "t", |_| {}))
                .await
                .expect("the stream waited without a limit");
            assert!(stream.is_err());
        });
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn refresh_status_401_is_terminal_others_transient() {
        use reqwest::StatusCode;
        // A success status is not a failure — the caller decodes the rotated pair.
        assert!(classify_refresh_status(StatusCode::OK).is_none());
        // 401 is the relay REJECTING the refresh token (reuse detection revoked the family on
        // a spent token) — terminal, sign in again.
        assert!(matches!(
            classify_refresh_status(StatusCode::UNAUTHORIZED),
            Some(RefreshFailure::Rejected(_))
        ));
        // Any other non-2xx is a server-side transient — retry; the refresh token is still valid.
        assert!(matches!(
            classify_refresh_status(StatusCode::INTERNAL_SERVER_ERROR),
            Some(RefreshFailure::Transient(_))
        ));
        assert!(matches!(
            classify_refresh_status(StatusCode::BAD_GATEWAY),
            Some(RefreshFailure::Transient(_))
        ));
    }
}
