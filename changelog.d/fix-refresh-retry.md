### Fixed
- **If you host a Relay: a lost connection no longer signs a device out.** If the connection dropped just as a device renewed its sign-in, the Relay took the device's next try for someone else using a copy, and you had to sign in again. The device can now try again for 2 minutes. Run the Relay's migrations (0019) when you update.
