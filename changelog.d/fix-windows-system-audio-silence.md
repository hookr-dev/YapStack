### Fixed

- **Rewind works on a quiet Windows PC.** Windows sends no system audio while nothing plays, and YapStack skipped that time instead of counting it as silence. A Rewind with both sources on could come back short or empty, or reach back to much older system audio, and the other speaker's lines were stamped early after every quiet stretch. Mac is unchanged.
- **System-only recordings on Windows keep their silences.** They used to contain only the parts where something played. The "No system audio detected" notice no longer appears during them.
