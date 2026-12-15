### Fixed
- **Turning on sync while an AI app reads your library.** On a Mac, an AI app that was partway through reading your library when sync started could get a "disk I/O error" or a "malformed" error. Sync now waits for that read to finish, and the AI app is told YapStack is updating, as it is for any read during the switch.
