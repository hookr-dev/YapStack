### Fixed

- **Restoring your sync server from a backup no longer loses changes.** Your devices used to say they were up to date while the changes made since the backup stayed missing from the server, and they could skip new ones. Now each device notices, catches up again and sends back what the server lost, including changes first made on a device you no longer have. Update every device: older versions don't notice. The first sync after this update downloads everything once to check, which can take a few minutes for a large library.
