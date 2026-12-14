### Fixed

- **Sync no longer hangs on a relay that stops answering**, for example after the computer sleeps mid-sync. It gives up and tries again later: after a minute with nothing received, or for an upload, after two minutes with nothing sent or answered. Signing out and turning sync off no longer wait on it. Large uploads and downloads, and pushes over a slow connection, keep going as long as they keep moving.
