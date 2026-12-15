// SPDX-License-Identifier: AGPL-3.0-only
//! The relay address inside a code (CRYPTO_SPEC §15.3).

use std::net::IpAddr;

use url::{Host, Url};

const MAX_ADDRESS_BYTES: usize = 255;

/// A relay address in the one form a code may carry. It is read with the same parser the
/// HTTP client uses, so the host shown to the user is the host that will be contacted.
/// Has no `Debug`: no part of a code may reach a log.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayAddress {
    text: String,
    this_computer: bool,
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
    #[error("The relay address has a path that can't be shared with another device. Use only letters, digits, single slashes and - . _ ~ in it.")]
    UnusualPath,
    #[error("The relay address is too long to share with another device.")]
    TooLong,
}

impl RelayAddress {
    /// Turn the address T has saved into the one accepted form. Capital letters in the scheme
    /// or host, a non-ASCII host name, a final dot on the host, a default port and final
    /// slashes are converted. The result names the same server, and one relay has one form.
    ///
    /// # Errors
    /// [`AddressProblem`], with a message to show.
    pub fn from_saved(saved: &str) -> Result<Self, AddressProblem> {
        let saved = saved.trim().trim_end_matches('/');
        // The parser silently drops tabs and line breaks and reads a backslash as a slash.
        if saved.chars().any(|c| c.is_control() || c == '\\') {
            return Err(AddressProblem::NotAnAddress);
        }
        let mut url = Url::parse(saved).map_err(|_| AddressProblem::NotAnAddress)?;
        if !matches!(url.scheme(), "https" | "http") {
            return Err(AddressProblem::NotHttp);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressProblem::HasUserInfo);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(AddressProblem::HasQueryOrFragment);
        }
        let host = url
            .host_str()
            .ok_or(AddressProblem::NotAnAddress)?
            .to_owned();
        if let Some(without_dot) = host.strip_suffix('.') {
            if without_dot.is_empty() || without_dot.ends_with('.') {
                return Err(AddressProblem::NotAnAddress);
            }
            let without_dot = without_dot.to_owned();
            url.set_host(Some(&without_dot))
                .map_err(|_| AddressProblem::NotAnAddress)?;
        }
        // Percent-encoding and empty segments would give one path several spellings.
        let usual = |b: u8| b.is_ascii_alphanumeric() || b"/-._~".contains(&b);
        if url.path().contains("//") || !url.path().bytes().all(usual) {
            return Err(AddressProblem::UnusualPath);
        }
        let text = url.as_str().trim_end_matches('/');
        if text.len() > MAX_ADDRESS_BYTES {
            return Err(AddressProblem::TooLong);
        }
        let this_computer = match url.host() {
            Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
            Some(Host::Ipv4(ip)) => is_this_computer(ip.into()),
            Some(Host::Ipv6(ip)) => is_this_computer(ip.to_canonical()),
            None => false,
        };
        Ok(Self {
            text: text.to_owned(),
            this_computer,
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

    /// Whether the address means the computer it is used on, so no other device can reach the
    /// relay with it. T makes no code then.
    #[must_use]
    pub fn is_this_computer(&self) -> bool {
        self.this_computer
    }

    /// What to show the user: the host, the port unless it is the scheme's default, and the
    /// path if there is one. Another port or path can be another person's relay. An
    /// international name is in its ASCII form (`xn--…`), so a look-alike letter can't pass
    /// for another host.
    #[must_use]
    pub fn shown(&self) -> &str {
        self.text
            .split_once("://")
            .map_or(self.text.as_str(), |(_, rest)| rest)
    }

    /// Whether the connection is not encrypted, so that both devices show the warning.
    #[must_use]
    pub fn is_plain_http(&self) -> bool {
        self.text.starts_with("http://")
    }
}

fn is_this_computer(ip: IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified()
}
