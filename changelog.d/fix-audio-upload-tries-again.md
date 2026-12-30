### Fixed
- **Recordings back up by themselves after an outage.** One failed upload used to need Try again or an app restart, and a short outage could mark everything that was waiting. YapStack now keeps trying, with pauses of up to 5 minutes, and doesn't encrypt a recording again for each try. "Failed to back up" still appears if it keeps failing.
