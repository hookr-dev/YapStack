### Fixed
- **If you host a Relay: after its database is emptied, devices that were signed in are asked to sign in again.** Before, pulling changes and a few other requests answered them with a server error, so the app kept retrying.
