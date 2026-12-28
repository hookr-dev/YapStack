//! The kinds of device that make dictations and recordings.

/// What `recording_device_type` holds on `dictation_history` and `sessions` (ADR 0017).
/// `vectors/device_types.json` lists the stored values; the desktop's TypeScript, which
/// writes its own rows, is tested against the same file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceType {
    Mac,
    Windows,
    Iphone,
}

impl DeviceType {
    pub const ALL: [DeviceType; 3] = [Self::Mac, Self::Windows, Self::Iphone];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mac => "mac",
            Self::Windows => "windows",
            Self::Iphone => "iphone",
        }
    }

    /// `None` is an unknown device, as `NULL` is: a later version may store a kind this
    /// one doesn't have.
    pub fn from_stored(stored: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == stored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_values_match_the_shared_list() {
        let shared: Vec<String> =
            serde_json::from_str(include_str!("../vectors/device_types.json")).unwrap();
        assert_eq!(DeviceType::ALL.map(DeviceType::as_str).as_slice(), shared);
        for t in DeviceType::ALL {
            assert_eq!(DeviceType::from_stored(t.as_str()), Some(t));
        }
    }

    #[test]
    fn a_kind_from_a_later_version_is_unknown() {
        for stored in ["", "Mac", "android"] {
            assert_eq!(DeviceType::from_stored(stored), None, "{stored:?}");
        }
    }
}
