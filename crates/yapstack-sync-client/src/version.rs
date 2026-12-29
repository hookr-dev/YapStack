// SPDX-License-Identifier: AGPL-3.0-only
//! Whether this app is older than the relay asks for.

use serde::Serialize;

/// Advisory that this client is behind the relay's published minimum (mirrors
/// `RelayVersionAdvisory` in `lib/sync.ts`). Rides on probe SUCCESS, never a failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VersionAdvisory {
    /// Minimum client version the relay publishes.
    pub(crate) min_client_version: String,
    /// Verbatim human-readable advisory line.
    pub(crate) raw: String,
}

/// The relay `min_client_version` to keep after one refresh: a fetched value (or its
/// absence) replaces the last-seen one; a failed fetch keeps it.
pub fn refreshed_min_client_version(
    fetched: Result<Option<String>, String>,
    last_seen: Option<String>,
) -> Option<String> {
    fetched.unwrap_or(last_seen)
}

pub fn advisory_for(
    app_version: &str,
    min_client_version: Option<&str>,
) -> Option<VersionAdvisory> {
    min_client_version.and_then(|min| compute_version_advisory(app_version, min))
}

/// A parsed semver-ish version: the `major.minor.patch` core (missing minor/patch read as 0)
/// plus the dot-separated pre-release identifiers. Build metadata (`+…`) is dropped, as
/// semver precedence ignores it. `None` on a non-numeric core, so an unparseable value
/// yields NO advisory rather than a fake one.
fn parse_semver(v: &str) -> Option<((u64, u64, u64), Vec<String>)> {
    let v = v.trim();
    let v = v.split('+').next().unwrap_or(v);
    let (core, pre) = v.split_once('-').map_or((v, ""), |(c, p)| (c, p));
    let mut parts = core.split('.');
    let major = parts.next()?.trim().parse().ok()?;
    let minor = parts.next().unwrap_or("0").trim().parse().ok()?;
    let patch = parts.next().unwrap_or("0").trim().parse().ok()?;
    let pre = if pre.is_empty() {
        Vec::new()
    } else {
        pre.split('.').map(str::to_owned).collect()
    };
    Some(((major, minor, patch), pre))
}

/// Semver 2.0.0 §11 precedence of two pre-release identifier lists. An empty list (a
/// release) ranks above any pre-release of the same core.
fn cmp_prerelease(a: &[String], b: &[String]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    for (x, y) in a.iter().zip(b) {
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(n), Ok(m)) => n.cmp(&m),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

/// True when `app_version` is strictly older than the relay's published
/// `min_client_version` (→ "update this app"), by semver precedence. Unparseable inputs →
/// `false` (no advisory); we never manufacture an advisory from garbage.
///
/// Prerelease-aware (ADR 0006 §5.9): `1.0.0-alpha.11 < 1.0.0-alpha.12 < 1.0.0`. This
/// replaces the T029 cores-only compare, under which every alpha compared equal and the
/// relay couldn't express "at least alpha.12". The relay's default floor is a prerelease
/// (`1.0.0-alpha.0`), so alpha builds aren't nagged by a relay left at its default.
pub(crate) fn client_is_older(app_version: &str, min_client_version: &str) -> bool {
    let (Some((a_core, a_pre)), Some((m_core, m_pre))) =
        (parse_semver(app_version), parse_semver(min_client_version))
    else {
        return false;
    };
    a_core
        .cmp(&m_core)
        .then_with(|| cmp_prerelease(&a_pre, &m_pre))
        .is_lt()
}

/// Build the version advisory when this client is behind the relay's minimum. Advisory
/// only — the direction is "update this app" because the relay publishes the MINIMUM
/// client version (§0.3), never "the server is behind".
pub(crate) fn compute_version_advisory(
    app_version: &str,
    min_client_version: &str,
) -> Option<VersionAdvisory> {
    if client_is_older(app_version, min_client_version) {
        Some(VersionAdvisory {
            min_client_version: min_client_version.to_string(),
            raw: format!(
                "This app is version {app_version}; your Relay requires at least \
                 {min_client_version}. Update YapStack to keep syncing."
            ),
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advisory_refresh_keeps_the_last_seen_minimum_when_the_relay_is_unreachable() {
        let last = Some("1.0.0-alpha.12".to_string());
        assert_eq!(
            refreshed_min_client_version(Ok(Some("1.0.0".into())), last.clone()),
            Some("1.0.0".to_string())
        );
        assert_eq!(
            refreshed_min_client_version(Ok(None), last.clone()),
            None,
            "a relay that publishes no minimum clears it"
        );
        assert_eq!(
            refreshed_min_client_version(Err("connection refused".into()), last.clone()),
            last,
            "an unreachable relay keeps the last-seen value"
        );
        assert!(advisory_for("1.0.0-alpha.11", last.as_deref()).is_some());
        assert!(advisory_for("1.0.0-alpha.12", last.as_deref()).is_none());
        assert!(advisory_for("1.0.0-alpha.11", None).is_none());
    }
}
