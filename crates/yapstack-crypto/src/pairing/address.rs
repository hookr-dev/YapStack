// SPDX-License-Identifier: AGPL-3.0-only
//! The relay address inside a code (CRYPTO_SPEC §15.3).

use url::Url;

const MAX_ADDRESS_BYTES: usize = 255;

/// A relay address in the one form a code may carry. It is read with the same parser the
/// HTTP client uses, so the host shown to the user is the host that will be contacted.
/// Has no `Debug`: no part of a code may reach a log.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayAddress {
    text: String,
    host: String,
}

/// Why a saved relay address can't go into a code. The messages are meant for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AddressProblem {
    #[error("The relay address is not a valid web address.")]
    NotAnAddress,
    #[error("The relay address must start with https:// or http://.")]
    NotHttp,
    #[error("The relay address contains a user name or password. Save it without them.")]
    HasUserInfo,
    #[error("The relay address contains a ? or #. Save it without that part.")]
    HasQueryOrFragment,
    #[error("The relay address is too long to share with another device.")]
    TooLong,
}

impl RelayAddress {
    /// Turn the address T has saved into the one accepted form. Capital letters in the scheme
    /// or host, a non-ASCII host name, a default port and final slashes are converted. The
    /// result names the same server.
    ///
    /// # Errors
    /// [`AddressProblem`], with a message to show.
    pub fn from_saved(saved: &str) -> Result<Self, AddressProblem> {
        let saved = saved.trim();
        // The parser silently drops tabs and line breaks and reads a backslash as a slash.
        if saved.chars().any(|c| c.is_control() || c == '\\') {
            return Err(AddressProblem::NotAnAddress);
        }
        let url = Url::parse(saved).map_err(|_| AddressProblem::NotAnAddress)?;
        if !matches!(url.scheme(), "https" | "http") {
            return Err(AddressProblem::NotHttp);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressProblem::HasUserInfo);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(AddressProblem::HasQueryOrFragment);
        }
        let host = url.host_str().ok_or(AddressProblem::NotAnAddress)?;
        let text = url.as_str().trim_end_matches('/');
        if text.len() > MAX_ADDRESS_BYTES {
            return Err(AddressProblem::TooLong);
        }
        Ok(Self {
            text: text.to_owned(),
            host: host.to_owned(),
        })
    }

    /// Accept only text that is already in that form.
    pub(super) fn from_code(text: &str) -> Option<Self> {
        Self::from_saved(text).ok().filter(|a| a.text == text)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The host to show. An international name is in its ASCII form (`xn--…`), so a
    /// look-alike letter can't pass for another host.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }
}
