### Fixed
- **Another device's notes could stay off a restored Relay.** This needed YapStack to close before it had sent the missing notes back, and an older copy of your library to sync in between. The notes stayed on this computer, but no new device got them. Sync now compares the whole library with the Relay again when that happens.
