// SPDX-License-Identifier: AGPL-3.0-only
//! The sign-in that waits between its two rounds, and the proof it sends (CRYPTO_SPEC §3).

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use uuid::Uuid;

use yapstack_common::auth::{LoginBeginRequest, LoginBeginResponse};

use crate::relay::send_json;
use crate::B64;

#[derive(Clone)]
pub struct PendingLogin {
    pub server_url: String,
    pub email: String,
    pub salt_enc: Vec<u8>,
    /// A10 proof-of-possession nonce from `login/begin` — 32 bytes, valid 5 minutes.
    pub nonce: Vec<u8>,
    /// When the nonce was issued (local clock), so a stale one is refreshed transparently.
    pub issued_at: Instant,
}

/// Decode the relay's A10 login nonce, failing closed when it is absent or malformed.
pub fn decode_login_nonce(nonce_b64: Option<&str>) -> Result<Vec<u8>, String> {
    let Some(n) = nonce_b64 else {
        return Err(
            "This relay didn't issue a sign-in challenge. It is older than this app — \
             update the relay (deploy/), then try again."
                .to_string(),
        );
    };
    let bytes = B64
        .decode(n.as_bytes())
        .map_err(|_| "relay nonce: invalid base64".to_string())?;
    if bytes.len() != 32 {
        return Err("relay nonce: expected 32 bytes".to_string());
    }
    Ok(bytes)
}

/// Nonces are valid for 5 minutes relay-side; refresh ours before it gets close.
pub const LOGIN_NONCE_MAX_AGE: Duration = Duration::from_secs(4 * 60);

/// A10 proof of possession: `(nonce_b64, proof_b64)` for a login/recover request.
pub fn login_pop(
    nonce: &[u8],
    dev_seed: &[u8; 32],
    client_id: Uuid,
    dev_pub: &[u8; 32],
    email: &str,
) -> (Option<String>, Option<String>) {
    let msg = yapstack_crypto::sign::login_pop_message(
        nonce,
        client_id.as_bytes(),
        dev_pub,
        &email.to_lowercase(),
    );
    let sig = yapstack_crypto::sign::sign_login_pop(dev_seed, &msg);
    (Some(B64.encode(nonce)), Some(B64.encode(sig)))
}

/// Re-run `login/begin` for a pending login to obtain a fresh nonce. The served salt MUST
/// equal the one the pending login stretched under (C3 hard-stop otherwise — a changed salt
/// mid-login is a substitution, not a refresh).
pub async fn refresh_login_nonce(pending: &PendingLogin) -> Result<Vec<u8>, String> {
    let url = format!("{}/auth/login/begin", pending.server_url);
    let resp: LoginBeginResponse =
        send_json(reqwest::Client::new().post(&url).json(&LoginBeginRequest {
            email: pending.email.clone(),
        }))
        .await?;
    let served_salt = B64
        .decode(resp.salt_enc.as_bytes())
        .map_err(|_| "relay salt_enc: invalid base64".to_string())?;
    if served_salt != pending.salt_enc {
        return Err(
            "Your Relay returned a different encryption salt mid sign-in — stopping for \
             your safety."
                .to_string(),
        );
    }
    decode_login_nonce(resp.nonce.as_deref())
}

pub fn pending_login_cell() -> &'static Mutex<Option<PendingLogin>> {
    static CELL: OnceLock<Mutex<Option<PendingLogin>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

/// A relay ties this install to one account. Say so, instead of the refusal it sends for a
/// second one. Creating an account can also get a bare 500 for that, which only means it when
/// this install has had an account before.
pub fn explain_second_account(error: String, creating: bool, had_account: bool) -> String {
    if error.contains("already enrolled under a different account") {
        "This device already has another account on this Relay. Sign in to that one, or use \
         another Relay."
            .to_string()
    } else if creating && had_account && error.starts_with("relay error 500") {
        "Your Relay couldn't create the account. If this device already has one there, sign in \
         to that one or use another Relay."
            .to_string()
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_account_on_one_server_is_explained() {
        let refused = || {
            "relay error 409: {\"code\":\"conflict\",\"message\":\"client_id is already enrolled \
             under a different account\"}"
                .to_string()
        };
        let broken = || "relay error 500: {\"code\":\"internal\"}".to_string();
        for creating in [true, false] {
            let told = explain_second_account(refused(), creating, true);
            assert!(
                told.starts_with("This device already has another account"),
                "{told}"
            );
        }
        let told = explain_second_account(broken(), true, true);
        assert!(
            told.contains("If this device already has one there"),
            "{told}"
        );
        // Anything else is the server's own problem, and stays as it was.
        assert_eq!(explain_second_account(broken(), true, false), broken());
        assert_eq!(explain_second_account(broken(), false, true), broken());
        let taken = "relay error 409: {\"message\":\"email already registered\"}".to_string();
        assert_eq!(explain_second_account(taken.clone(), true, true), taken);
    }
}
