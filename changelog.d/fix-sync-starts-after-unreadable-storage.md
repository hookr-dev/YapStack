### Fixed
- **On a Mac, clicking Deny no longer brings the keychain prompt back every few seconds.** YapStack asks again only when you click Try again in Settings → Sync, or do something else there.
- **Sync starts once password storage can be read again.** If it couldn't be read when you opened YapStack, sync stayed off until you restarted the app. It now starts by itself, or after you click Try again if you had clicked Deny.
- **A computer that waits for your answer after pairing keeps the question while its password storage can't be read.** It used to say "Sync isn't set up here" and offer a new code. Now you can answer again.
- **Sync keeps running if turning it off fails.** It used to stop while Settings still said it was on.
