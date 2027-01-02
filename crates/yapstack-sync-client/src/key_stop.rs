// SPDX-License-Identifier: AGPL-3.0-only
//! Why this device can't go on with the account's key, for an app to show (CRYPTO_SPEC §16.5,
//! §16.9). Kept in memory only: what asks for the key after a restart finds it out again.

use serde::Serialize;
use yapstack_crypto::rotation::RotationError;

use crate::device_list::LIST_DOESNT_FIT_KEY;
use crate::key_check::forget_last_question;
use crate::key_follow::FollowError;
use crate::keys::EARLIER_KEYS_UNREADABLE;
use crate::saved_list::{OTHER_KEY_IN_PLACE, REMOVED_DEVICE_BACK_IN_PLACE};
use crate::status::PubCell;
use crate::types::Session;
use crate::wake::drain_wake;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum KeyStopKind {
    /// The relay is on an earlier key than this device.
    RelayWentBack,
    /// A check of a changed key failed. Signing in again can prove the key another way.
    NotConfirmed,
    /// The list that came with the changed key brings back a removed device.
    RemovedDeviceBack,
    /// Signing in again found a key that isn't proven to follow this device's.
    OtherKey,
    /// Signing in again found that the relay's earlier keys are missing or don't open.
    EarlierKeysUnreadable,
    /// The account's key doesn't fit the list: found by signing in again, or on the first key.
    ListDoesntFit,
}

const RELAY_WENT_BACK: &str = "Your Relay went back to an earlier encryption key, so nothing is \
     being sent. Update YapStack to go on. Don't sign out: that deletes this computer's newer keys.";

const NOT_CONFIRMED: &str = "Your account's encryption key was changed, but this computer \
     couldn't confirm it. Sign in again to go on.";

impl KeyStopKind {
    const ALL: [Self; 6] = [
        Self::RelayWentBack,
        Self::NotConfirmed,
        Self::RemovedDeviceBack,
        Self::OtherKey,
        Self::EarlierKeysUnreadable,
        Self::ListDoesntFit,
    ];

    pub fn sentence(self) -> &'static str {
        match self {
            Self::RelayWentBack => RELAY_WENT_BACK,
            Self::NotConfirmed => NOT_CONFIRMED,
            Self::RemovedDeviceBack => REMOVED_DEVICE_BACK_IN_PLACE,
            Self::OtherKey => OTHER_KEY_IN_PLACE,
            Self::EarlierKeysUnreadable => EARLIER_KEYS_UNREADABLE,
            Self::ListDoesntFit => LIST_DOESNT_FIT_KEY,
        }
    }

    /// Only a sign-in finds these out, so signing in again would end the same way.
    fn found_by_signing_in(self) -> bool {
        matches!(
            self,
            Self::OtherKey | Self::EarlierKeysUnreadable | Self::ListDoesntFit
        )
    }

    /// After `follow_key_change` failed with `e`.
    fn after_following(before: Option<Self>, e: &FollowError) -> Option<Self> {
        match e {
            FollowError::RelayWentBack { .. } => Some(Self::RelayWentBack),
            FollowError::Refused(RotationError::BringsBackRemoved) => Some(Self::RemovedDeviceBack),
            FollowError::Refused(_) if before.is_some_and(Self::found_by_signing_in) => before,
            FollowError::Refused(_) => Some(Self::NotConfirmed),
            // The relay may have put another account key in place (CRYPTO_SPEC §16.9).
            FollowError::NoChange(RotationError::ListSignature) => Some(Self::ListDoesntFit),
            FollowError::NoChange(_)
            | FollowError::TryLater(_)
            | FollowError::Unauthorized
            | FollowError::NotAllowed
            | FollowError::NotSignedIn
            | FollowError::Storage(_) => before,
        }
    }

    /// After a sign-in over the sign-in `live` failed and said `said`.
    fn after_sign_in(before: Option<Self>, live: Option<&Session>, said: &str) -> Option<Self> {
        let newer_keys = live.is_some_and(Session::holds_newer_keys);
        // While the relay is on an earlier key, that is still why.
        if before == Some(Self::RelayWentBack) || !(before.is_some() || newer_keys) {
            return before;
        }
        Self::ALL
            .into_iter()
            .find(|stop| {
                (stop.found_by_signing_in() || *stop == Self::RemovedDeviceBack)
                    && stop.sentence() == said
            })
            .or(before)
    }
}

static KEY_STOP: PubCell<Option<KeyStopKind>> = PubCell::new();

/// Why sync stopped on this device, if it did.
pub fn key_stop() -> Option<KeyStopKind> {
    KEY_STOP.get()
}

/// The relay has given this device's key as the account's since the app started.
static KEY_CONFIRMED: PubCell<bool> = PubCell::new();

/// This device has the account's key.
pub(crate) fn note_key_confirmed() {
    KEY_CONFIRMED.set(true);
    clear_key_stop();
}

/// This device is signed out.
pub fn forget_key_state() {
    KEY_CONFIRMED.reset();
    forget_last_question();
    clear_key_stop();
}

/// Whether signing out may delete keys that are nowhere else (CRYPTO_SPEC §16.9): sync is stopped,
/// or the account's key was changed before and the relay hasn't confirmed this device's since the
/// app started. It may have gone back to an earlier one.
pub fn signing_out_may_delete_keys(session: &Session) -> bool {
    key_stop().is_some() || session.holds_newer_keys() && !KEY_CONFIRMED.get()
}

/// Wakes the sync loop, which holds still
/// while it is stopped.
pub fn clear_key_stop() {
    if KEY_STOP.set_if_changed(None) {
        drain_wake().notify_one();
    }
}

/// Returns why sync stopped, if it did.
pub(crate) fn note_not_followed(e: &FollowError) -> Option<KeyStopKind> {
    let stop = KeyStopKind::after_following(key_stop(), e);
    KEY_STOP.set(stop);
    stop
}

/// The relay names key number `relay` in every cycle and gives the key of number `device`.
pub(crate) fn note_contradiction(relay: u32, device: u32) {
    KEY_STOP.set(Some(if relay < device {
        KeyStopKind::RelayWentBack
    } else {
        KeyStopKind::NotConfirmed
    }));
}

pub(crate) fn note_sign_in_failed(live: Option<&Session>, said: &str) {
    KEY_STOP.set(KeyStopKind::after_sign_in(key_stop(), live, said));
}

#[cfg(test)]
mod tests {
    use super::KeyStopKind::*;
    use super::*;
    use crate::test_support::sample_session;

    const REFUSED: FollowError = FollowError::Refused(RotationError::Chain);

    #[test]
    fn a_change_that_cannot_be_followed_stops_with_its_reason() {
        let after = KeyStopKind::after_following;
        let back = FollowError::RelayWentBack {
            relay: 1,
            device: 2,
        };
        let removed = FollowError::Refused(RotationError::BringsBackRemoved);
        assert_eq!(after(None, &back), Some(RelayWentBack));
        assert_eq!(after(None, &REFUSED), Some(NotConfirmed));
        assert_eq!(after(None, &removed), Some(RemovedDeviceBack));
        // An account that never changed its key sees nothing new.
        let first_key = FollowError::NoChange(RotationError::BringsBackRemoved);
        assert_eq!(after(None, &first_key), None);
        // Unless another key signed the list: nothing may be sent under this one then.
        let other_key = FollowError::NoChange(RotationError::ListSignature);
        assert_eq!(after(None, &other_key), Some(ListDoesntFit));
        // No answer says nothing.
        for before in [None, Some(NotConfirmed), Some(OtherKey)] {
            let later = FollowError::TryLater("no answer".into());
            assert_eq!(after(before, &later), before);
            assert_eq!(after(before, &FollowError::Unauthorized), before);
        }
    }

    #[test]
    fn sign_in_again_is_not_said_twice() {
        let signed_in = sample_session();
        let failed =
            |before, said: &str| KeyStopKind::after_sign_in(before, Some(&signed_in), said);
        for (stop, said) in [
            (OtherKey, OTHER_KEY_IN_PLACE),
            (EarlierKeysUnreadable, EARLIER_KEYS_UNREADABLE),
            (ListDoesntFit, LIST_DOESNT_FIT_KEY),
        ] {
            let now = failed(Some(NotConfirmed), said);
            assert_eq!(now, Some(stop));
            // The next check of the key fails as before.
            assert_eq!(KeyStopKind::after_following(now, &REFUSED), now);
            assert!(!stop.sentence().contains("Sign in again"));
            assert_eq!(failed(Some(RelayWentBack), said), Some(RelayWentBack));
        }
        assert_eq!(
            failed(Some(NotConfirmed), REMOVED_DEVICE_BACK_IN_PLACE),
            Some(RemovedDeviceBack)
        );
        // A wrong password is no reason.
        assert_eq!(
            failed(Some(NotConfirmed), "That password is wrong."),
            Some(NotConfirmed)
        );
    }

    #[test]
    fn a_failed_sign_in_alone_stops_only_a_device_with_newer_keys() {
        let failed =
            |live: Option<&Session>| KeyStopKind::after_sign_in(None, live, OTHER_KEY_IN_PLACE);
        let first_key = Session {
            epoch: 0,
            keyring_b64: None,
            ..sample_session()
        };
        let changed = Session {
            epoch: 1,
            ..sample_session()
        };
        assert_eq!(failed(None), None);
        assert_eq!(failed(Some(&first_key)), None);
        assert_eq!(failed(Some(&changed)), Some(OtherKey));
    }
}
