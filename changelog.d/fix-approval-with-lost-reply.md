### Fixed
- **Approving or removing a device works when the connection drops at the wrong moment.** The change could go through on your Relay while YapStack said it had failed, and trying again said the request was gone. YapStack now checks what happened.
