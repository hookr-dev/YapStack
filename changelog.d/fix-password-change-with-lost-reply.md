### Fixed
- **Changing your sync password works when the connection drops at the wrong moment.** The new password could already count while YapStack said the change had failed, and trying again said the current password was wrong. YapStack now checks what happened.
