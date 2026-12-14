# Changelog

All notable changes to YapStack will be documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed
- **If you host a relay: a device catching up on large changes no longer uses memory without limit.** The relay now sends at most 8 MiB of encrypted changes at a time (more only when a single change is larger), and checks re-sent changes without loading the stored copies. Apps need no update.
- **If you host a relay: it can now check and clean up its own audio storage.** With the standard Docker setup the relay looked for MinIO at the address meant for your devices, which it couldn't reach, so audio that had been replaced was never deleted. It now uses the internal address. The first cleanup runs a minute after the upgrade and may free space that built up.
- **If you host a relay: re-uploading a recording no longer takes the existing copy away first.** If the new upload was interrupted, your other devices couldn't play the recording and the relay could later delete the only copy it had. The existing copy now stays until the new one has arrived. Recordings already caught by this go back to the copy that did arrive, about a minute after the upgrade. Apps need no update. (Relay migration 0015.)
- **If you host a relay: many devices signing in at once no longer stall it.** Each sign-in held one database connection while waiting for a second, so 16 at the same moment could leave the relay unresponsive for up to 30 seconds.

### Security
- **If you host a relay: it won't start on the example secrets any more.** A relay still using a `CHANGE-ME-…` value from `.env.example`, or a `JWT_SECRET` under 16 characters, now stops and names the setting; see "Replacing an example secret" in `docs/self-hosting.md`. Building the image no longer copies `.env`, database dumps, storage backups or `.git` into the builder. MinIO's web console now opens only from the host itself (`MINIO_CONSOLE_BIND` changes that); its storage port is unchanged.

## [1.0.0-alpha.14] - 2026-12-14

YapStack now lives where you work: in your Mac's notch or a small pill, and in a menu bar panel you can record from. This release also cleans up your dictation, adds Claude and Gemini, lets AI apps on your computer read your library, makes sync much sturdier, and redesigns settings and first-run setup.

**Before you update:**
- **Going back to alpha.13 isn't supported.** AI settings move to a new format that earlier versions can't read.
- **Your dictation slots keep pasting what they paste today.** They're set to the new Verbatim style. Choose Standard on a slot to get cleaned-up text.
- **AI profiles are gone.** You now choose a provider and a model. Check Settings → AI after updating.
- **If you use sync, update every device.** Older versions don't notice when the sync server was restored from a backup. The first sync after updating downloads everything once to check, which can take a few minutes for a large library.

### Added
- **The notch, or a small pill, shows what YapStack is doing.** While you record or dictate it shows an amber dot, your mic level and the time, and it briefly says Saved, Pasted or Update ready. Macs with a notch use the notch; other displays and Windows show a pill under the menu bar or above the taskbar. It appears on the display you're working on, and it's left out of screen recordings and screen sharing. Point at it to see how much Rewind holds, or click it to stop.
- **A menu bar panel (the tray on Windows).** Click the icon to start or stop a recording, start from earlier, and copy your latest dictations without leaving the app you're in. On a Mac you can paste a dictation straight into the app you were using. Its eye button hides dictation text while you share your screen.
- **Dictation styles.** Each slot has a style: Verbatim pastes what was recognised; Standard removes "um"s and restarts; Formal also writes "gonna" as "going to" and ends with a period; Casual leaves off the closing period.
- **Spoken punctuation and layout, in English.** Say "comma", "period", "question mark", "new line" or "bullet point". When the word is part of what you mean, as in "a period of two weeks", it stays a word.
- **Numbers the way you'd type them, in English.** "Three thirty pm" becomes "3:30 pm" and "five dollars and fifty cents" becomes "$5.50". Small numbers in ordinary sentences stay as words.
- **Your words.** Save names and terms you want spelled one way, and what dictation mishears for them. They stay on this device and aren't sent with an AI rewrite.
- **Claude and Gemini** can be connected with an API key, next to OpenAI, OpenRouter and models on your computer.
- **Let AI apps read your library.** Settings → Agents lets apps such as Claude Code, Codex and Cursor read your library on this computer. It's off until you turn it on, you choose what they can see, and recent activity shows which app asked for what. Anything an app reads may be sent to its own AI provider.
- **Settings search.** Find any setting by its name, or a word you might use for it, and jump straight to it. Press ⌘F (Ctrl+F on Windows) in Settings.
- **A recording log** in Settings → Advanced → Diagnostics: a timeline of each recording, without any of your words, with a Copy button for support.

### Changed
- **Search (⌘K) finds a recording from some of your words,** even when they're spread across a conversation. The best matches come first, and a phrase in double quotes matches exactly. AI chat and connected AI apps search the same way.
- **First-run setup takes one step at a time** and includes your first dictation. The speech model downloads in the background meanwhile, and setup picks up where you left off after a quit.
- **Settings is redesigned,** with a sidebar, plainer pages and an Advanced fold for power-user settings. Audio is now called Recording, and Insights is now Live insights. A new About page says what leaves this computer.
- **AI setup is simpler.** Connect a provider from a gallery, then choose a default model and, if you like, separate models for AI actions, dictation AI rewrite and Live insights. A removed or switched-off provider's choices show as Unavailable; nothing is quietly sent to another provider.
- **The model picker recommends** the newest version your account has of each model family, says what each is good for, and keeps older models folded away. Your chosen models never change by themselves.
- **Live insights open from the notch or pill** as a drawer you can fold away, or pull off into a card you can put anywhere.
- **Rewind is easier to understand.** The panel shows what it holds as a waveform, and its controls say "Start from earlier" in plain words.
- **The menu bar icon and title bar show what the mic is doing:** Rewind on or paused, recording, dictating, or that YapStack needs you.
- **Updates download in the background** and can wait until your recording has saved.
- **Quitting during a recording asks first,** then saves it.
- **Amber now only means recording or dictating.** Warnings use plain text with an icon, and failures are red.
- **Errors read as one plain sentence with one button,** with the details behind "Details".
- **A new Sync page.** It starts by asking whether you already use YapStack on another device. It then shows whether sync is working, your devices and when each was last seen, and your account, and each problem says what to do.
- **Sync setup warns you about `http://` addresses,** which others on your network can read.
- **A device only backs up and plays recordings from the folders it records into.**
- Shorter wording across the app, and the sync server is called the Relay everywhere.

### Removed
- The floating recording indicator. The notch or pill replaces it.
- The Transcription settings page. Speech details are now in Settings → Advanced.
- The speaker diarization switch, which was always off and couldn't be turned on.

### Fixed
- **Nothing you save while sync is being turned on goes missing,** and the first thing you save after it's on is kept. If you turned on sync in an earlier version, keep the file `yapstack.db.pre-sync-backup`: anything that went missing may still be in it.
- **A sync setup that's cut short never leaves you with an empty library.** If YapStack can't open your library at all, it tells you why and what to try instead of crashing.
- **Waiting for approval, or leaving sync off, no longer signs you out** after 15 minutes.
- **Signing in again starts sync again,** and signing out or turning sync off during setup now sticks.
- **A very long note no longer holds up everything else.** Notes up to 5 MB sync. The Sync page lists anything bigger, and the rest keeps syncing.
- **Restoring your sync server from a backup no longer loses changes.** Your devices notice, catch up and send back what the server lost.
- **Moving to an account on another sync server brings your whole library.** YapStack tells you first if any recordings will stay behind.
- **A device you removed says so and stops asking the server.**
- **Sync gives up on a server that stops answering** and tries again later, so signing out or turning sync off never hangs.
- **Your device list can't be rolled back.** Signing in or approving a device refuses an older list from the server, and shows a way forward if the server really was restored.
- **Sync stops on a reply from the server that doesn't match** what this device sent, instead of skipping changes.
- A device asking to join can be reviewed while sync is off on this device.
- Sync setup no longer moves on before the device is approved when the Relay can't be reached.
- A new device gets a big library faster, and editing notes, dictations and transcripts no longer slows down as your library grows.
- **YapStack no longer asks for Screen Recording on every launch** on a Mac. It asks only when you want to record system audio.
- **Dictation keeps going when you plug in or remove a headset.**
- **Recordings stay in step with their transcript after a microphone change,** and the mic and system audio stay in step with each other.
- **On Windows, Rewind works while nothing is playing,** and recordings of system audio alone keep their quiet stretches.
- One-word dictations such as "yes" and "thanks" are no longer dropped.
- If a dictation's AI rewrite fails, you're told why, and your words are still delivered as spoken.
- Chat with current OpenAI models can use YapStack's tools again, such as finding and tagging sessions.
- AI apps find words with a hyphen, such as "follow-up".
- "Period" stays a word in phrases about time, such as "a busy period".
- If a recording is cut off by a crash, the next launch tells you how much was saved.
- With more than one display, the notch, pill and Live insights follow you to the display you're working on.
- On Windows, the space around the pill and Live insights no longer blocks clicks to the window behind, and the panel keeps clear of the taskbar.

### Security
- **AI replies no longer load images from the web.** Hidden instructions in a file or transcript could have used an image address to send out your text.
- **Failed AI requests no longer put the server's reply in YapStack's log.** It could repeat what you said.
- **Hide text covers more,** including session titles in the menu bar panel.
- **While you hide a folder from AI apps,** they also can't read dictations saved as notes you've since deleted, and deleting a hidden folder asks first. This doesn't yet cover a folder deleted on another synced device.

## [1.0.0-alpha.13] - 2026-11-22

The biggest update since the first alpha: optional end-to-end-encrypted sync between your devices, transcription on the Neural Engine on Apple silicon Macs, Parakeet as the only speech engine, more accurate transcripts around pauses and rewinds, and long transcripts that open and scroll quickly.

**Before you update:**
- **macOS 13 Ventura is no longer supported.** The updated app won't open on macOS 13. Stay on 1.0.0-alpha.12, or update macOS first.
- **Whisper is removed.** Transcription runs on Parakeet TDT v3, which covers English and 24 other European languages. If you used Whisper, YapStack switches you to Parakeet and downloads its model on first launch.
- **Apple silicon Macs download a new model** (about 630 MB) on first launch. The previous model is deleted once the new one has worked.
- **Sync is optional and runs through a relay you host.** There is no hosted sync service; see `docs/self-hosting.md`.

### Added
- **Optional end-to-end-encrypted multi-device sync** (off by default at runtime; release builds now include the `sync` feature). Devices sync through a self-hosted blind relay (`deploy/` Docker stack: server + Postgres + MinIO) that stores only ciphertext: notes, sessions, transcripts, and dictations converge via on-device CRDT merge; audio syncs as encrypted blobs with on-demand fetch and a one-time library backfill; new devices join via a fingerprint-approval ceremony; live sessions render as read-only follow-along on other devices; sync status is honest end-to-end (catching-up counts, unreadable-changeset quarantine warnings, distinct unreachable/expired states). See `docs/self-hosting.md` and `docs/CRYPTO_SPEC.md`.
- **Sync can gain new kinds of data safely.** A later release can now add a new synced table: on a synced device it is set up for sync before the upgrade is recorded, and setup that stopped part-way (a crash, a quit) finishes on the next launch or when sync starts. If setup can't finish, Settings → Sync shows "Part of this device's sync setup didn't finish" and asks you to restart; changes of that kind from your other devices are kept and apply once it does. While syncing, features that write a new kind of data stay off until every recent device can receive it. No table is added in this release.
- **Sync tells you when a device needs updating.** Settings → Sync now shows "Update YapStack to keep syncing" when the account holds changes this version can't apply, "Another device needs you to update YapStack" when this device is holding the others up, and, when this device's changes need every recent device to update first, which devices those are (with *Remove* for any you no longer use). Changes that need a newer build wait in order while everything else keeps syncing. The relay's update advisory now compares pre-release versions properly (`1.0.0-alpha.11` is older than `1.0.0-alpha.12`), is rechecked while syncing (at start, on reconnect and every 15 minutes) instead of only in the setup wizard, and shows on Settings → Sync.
- **The sync relay tracks which devices can handle new kinds of synced data.** Each device's pull now reports a sync capability level, and the relay keeps a per-account floor. Once the floor is raised, a device below it is told "Update YapStack to keep syncing" instead of receiving data it can't apply, and the relay refuses changes that need a higher floor than it holds. A raise succeeds only when every device seen in the last 30 days is ready; otherwise the relay names the devices that need updating. The relay's default minimum app version becomes `1.0.0-alpha.0`, so pre-release builds aren't told to update. If you host a relay, update it before you update the app. (Relay migration 0014.)
- **Devices prove they hold their key when signing in.** The relay now issues a one-time challenge at sign-in that the device signs with its own key, so knowing the password alone can no longer impersonate another device. Older app builds still sign in but cannot sync until updated, and every device is asked to sign in once after the relay upgrade. (Relay migration 0013.)
- **Remove a device.** Each other device's tile on Settings → Sync gains *Remove* (asks for your password): the device's sign-in is cancelled, it can no longer send changes, and it must be approved again to rejoin. It keeps what it already had, and if whoever has it knows your password you should change it too. (Relay migration 0012.)
- **Turn sync off without signing out.** Settings → Sync gains a *Turn off* control; the device stops syncing and stays signed in, and turning sync back on resumes where it left off.
- **Change your sync password.** Settings → Sync → Account gains *Change password* (asks for the current one), and the setup wizard offers a new password right after a recovery-code sign-in so a forgotten password stops working. Your other devices are signed out and ask for the new password; your encryption key and local notes are untouched. (Relay migration 0011.)
- **Recovery on a new device works even when every other device is gone.** Signing in with the recovery code now enrols the device and lets it add itself to the account's device list once, so a user who lost their only device is no longer stuck waiting for an approval nobody can give. The security code changes when this happens; other devices see it as a normal update. (Relay migration 0010.)
- **Transcript copy & export.** The session actions (⋮) menu gains **Copy transcript** (to the clipboard) and **Export transcript** (save as Markdown/text), each offering the full transcript, just your side, or just the other speaker's side. Copy and Export are grouped with "Show audio file" as a distinct content-export section of the menu.
- **The Neural Engine model in Settings and status.** On Apple silicon, the status popover names the accelerator "Neural Engine", or "Neural Engine + CPU" when some of the model's heavy work runs elsewhere, or "Core ML" on macOS before 14.4, which can't say where it runs. While the model's first load optimizes it for the Neural Engine, the title bar and the popover say "Preparing model…", and the popover and Settings → Transcription add "Optimizing for the Neural Engine. The first time can take a minute." Settings → Transcription names the models "Parakeet TDT v3 · Neural Engine" and "Parakeet TDT v3 · CPU/GPU", with their download size in decimal MB, and lists the Neural Engine model next to the previous one when both are on disk. A model can be deleted when it isn't in use and no model is being set up. After a failed switch, Settings says "Couldn't set up the Neural Engine model. Using the previous model." (the same text as the warning) and offers *Try again*. Windows and Intel Macs are unchanged apart from the model's new name.
- **Paginated logs.** The Logs panel loads more recent entries on open and adds a "Load older entries" control to page further back through the in-memory buffer.

### Changed
- **Macs with Apple silicon transcribe on the Neural Engine.** On the first launch after this update, YapStack downloads the CoreML build of Parakeet TDT v3 (about 630 MB, each file checked against its SHA-256) and runs it on the Neural Engine, which used about a quarter of the energy per minute of audio on an M5 Pro. The first load compiles the model for this Mac and is slow (23 s on an M5 Pro); later loads take under a second. Once the new model has loaded and run once, the old model (about 670 MB) is deleted. If the download, the check or the load fails, YapStack keeps transcribing on the old model, shows a warning saying why once, and tries the switch again after the next YapStack update. Windows and Intel Macs are unchanged. A model that fails to load now fails engine setup with an error instead of showing the engine as ready.
- **YapStack now needs macOS 14 Sonoma or later.** macOS 13 Ventura is no longer supported. The next Mac transcription engine runs on Apple's Neural Engine through a framework that needs macOS 14 (ADR 0008). On macOS 13, don't install this update, because the updated app won't open there; keep using 1.0.0-alpha.12, or update macOS first. If you already updated on macOS 13, reinstall 1.0.0-alpha.12 from [Releases](https://github.com/hookr-dev/YapStack/releases).
- **Transcription on CPU is about 20% faster.** Parakeet now sizes its CPU thread pool to the machine (its physical cores, up to 8, instead of a fixed 4), with threads that sleep between operations instead of spinning. On an M5 Pro this transcribes about 20% faster for about 13% more CPU time per second of audio; accuracy is unchanged. Audio already at 16 kHz is no longer copied through the resampler, and live chunks reuse one resampler instead of building a new one each time; resampled audio now keeps its last few milliseconds, which were dropped before. New model downloads are pinned to a fixed revision and checked against their SHA-256 before they're used, and the unused `nemo128.onnx` file is no longer downloaded (existing installs keep working and download nothing). Set `YAPSTACK_PARAKEET_THREADS=N` to override the thread count.
- **New kinds of synced data never reach a sync server that can't hold them back.** Before sending changes that older devices can't apply, YapStack now checks that the sync server enforces the account's capability floor. A server too old to do that gets none of them, and Settings → Sync shows "Your sync server needs an update"; changes from your other devices still arrive. Data added in a later release that isn't explicitly listed is treated as new by default. When other devices hold up a floor raise, YapStack asks again after 1 minute, then less often up to every 15 minutes, and straight away when a device is removed, when the devices holding it up update or leave, or when another device raises or asks for a level.
- **Sync relay refuses writes from unapproved devices.** A device that has signed in but not yet been approved from another device can no longer push changes or reserve audio uploads; it can still read. A device signed in with a recovery code is told it must be enrolled before sync can be turned on. The relay also returns reclaimed audio storage to the account's usage counter when it garbage-collects a blob.
- **Parakeet uses the GPU by default on Windows.** WebGPU acceleration was opt-in behind `YAPSTACK_PARAKEET_ACCEL=webgpu` while it awaited hardware validation; that validation passed, so Windows now runs Parakeet on the GPU automatically. If the GPU can't initialize, transcription falls back to CPU and says so in the logs instead of silently pretending it used the GPU. Set `YAPSTACK_PARAKEET_ACCEL=cpu` to force CPU (#81).
- **Long transcripts stay responsive while recording.** Each new segment used to redraw every segment already in the transcript, which got slow in long sessions (thousands of segments). Now only the new segment is drawn, and the transcript shares one right-click menu instead of building one per segment.
- **Long transcripts open and scroll quickly.** The transcript now draws only the segments on screen, plus a few either side, so a session with thousands of segments opens and scrolls as fast as a short one. A segment you're editing stays put while you scroll away and back.
- **Transcripts open at the latest line, instantly.** Opening any session's transcript now shows its last line straight away instead of animating down from the top. A live session keeps following new lines as before. Pausing playback no longer jumps the transcript to the bottom.
- **Drag-select picks whole rows between the drag's top and bottom.** Every segment between where the drag starts and ends is selected, whichever side its bubble is on, including segments that scrolled out of view during the drag.
- **Folder dialog reframed around AI context.** The folder description is now the prominent "Context for AI" field, and the icon grid collapses into an expandable picker. The transcript bulk-selection bar's copy is simplified to a single attributed-markdown copy.

### Removed
- **Old Neural Engine compile caches are removed automatically.** macOS keeps one compiled copy of the model per macOS version, and never reads an older version's copy again. At startup, YapStack deletes the copies for other macOS versions from its own cache folder. Each removal is noted in the log.
- `YAPSTACK_PARAKEET_ACCEL=coreml` and the sidecar's `coreml` build feature are gone. Auto never chose the ORT CoreML provider; the value now logs as unrecognised and runs Auto.
- **Old model files are removed automatically.** At startup YapStack deletes the model files it no longer uses: the old Whisper models, the full-precision Parakeet model (about 2.5 GB) that only Intel Macs downloaded, and an unused Parakeet preprocessor file. Each one removed is noted in the log. There is no longer a "Remove old Whisper models" row in Settings → Transcription.
- **Whisper engine removed.** Transcription now runs on Parakeet TDT v3 only, which auto-detects 25 European languages; other languages are not supported yet. If you used Whisper, YapStack switches you to Parakeet and downloads its model once on first launch (about 670 MB); without a network connection the engine shows an error with Retry until the download succeeds. Vocabulary hints and the Max Chunk, Silence Pause, Prompt Context and Prompt Decay settings are gone; they only affected Whisper.
- Whisper engine (ADR 0005): the sidecar's `whisper` and `metal` Cargo features, the `whisper-rs` dependency and the cmake build requirement are gone (default features are now `parakeet`); the `get_available_models`, `download_model`, `delete_model` and `update_vocabulary_hints` Tauri commands, the `whisper_model` arg of `init_transcription_client`, and the `initial_prompt` / `single_segment` sidecar IPC fields are removed; the sidecar now exits with code 2 on an unknown `--engine` value instead of falling back to Whisper.

### Fixed
- **Segment context-menu reliability on upgraded databases.** Editing, hiding, and deleting transcript segments failed on databases whose sync schema was upgraded across builds; the app now detects and repairs stale change-tracking triggers automatically at startup, and database errors surface their real cause in toasts and logs instead of a generic failure.
- **Edit in a transcript segment's right-click menu opens the editor.** The still-open menu took focus back from the segment, so it left edit mode straight away. The edit now starts once the menu has closed.
- **Other work no longer stalls while a long recording is saved.** When a recording stops, its audio is converted to MP3 before it shows as stopped, which still takes about a minute for a 5–6 h recording. That conversion now runs on its own thread instead of holding up other background work in the app while it finishes.
- **Disconnecting Bluetooth headphones no longer ends a recording.** When headphones drop, macOS often switches the default mic and speakers back and forth a few times within seconds. Each switch that landed on the device YapStack had already moved to was counted as a failed restart, so after three, a recording of both mic and system audio stopped even though it was capturing fine on the built-in mic and speakers. Those switches now count as successful, and the recording carries on.
- **Enter starts a new line in notes again.** Pressing Enter at the end of a paragraph, heading, list item, checklist item, or citation pill did nothing after a dependency update installed two copies of the editor's document library. The lockfile now holds one copy.
- **A transcription model that can't run now fails when it loads.** The silent warm-up run right after loading used to only log a failure, so a broken model loaded "successfully" and then failed every chunk. Now the load fails with that error, and the engine shows it. On the GPU (WebGPU on Windows), a warm-up the GPU can't run falls back to the CPU and says so, the same as a GPU that fails to start.
- **Stopping a recording no longer adds a stray "Yeah." or "Okay." to the end of the transcript.** When you stopped while nobody was talking, the last ~0.4 s of room noise was still sent to the engine, which heard a word in it about 4 times in 10 on a LibriSpeech room-tone probe. Stop now sends that audio only if the voice detector hears speech in it. Fragments under 0.35 s (cut right after someone starts speaking, e.g. by a dictation hotkey or by stop) are no longer transcribed either, and a long backlog flushed at stop is split at pauses without leaving a sub-2 s piece.
- **Rewinding while someone is talking no longer loses the words at the rewind point.** The rewound audio ended mid-sentence and live transcription started a new chunk mid-word, so the words on either side of that point were often dropped. The sentence in progress is now transcribed as one piece by live transcription. On a LibriSpeech replay with the rewind point mid-speech this took WER from 7.9% to 5.4%.
- **Rewind (backfill) transcripts no longer drop words at their 5 s job boundaries.** The historical audio of a rewound session is sent to the engine in jobs of at most 5 s, and the split used to leave pieces as short as 30 ms that the engine decoded to nothing, dropping the words in them. Every piece is now at least 2 s. On a LibriSpeech replay this cut backfill empty chunks from 60 to 8 and backfill WER from 6.6% to 5.9%.
- **Parakeet no longer returns nothing for some chunks of clear speech.** When a chunk at least 2 s long with audible sound comes back empty, the same model decodes it again with up to three slightly shorter windows (200 ms off the end, 80 ms off the start, then 400 ms off the end) and keeps the first result of two or more words. Each retry adds about 0.2 s. In a replay of long LibriSpeech recordings, every empty live chunk was recovered (word error rate 3.73% → 2.73%), and backfill went from 10.1% to 6.2%. On generated noise and quiet speech, the retries added no text.
- **Speech right after a long uninterrupted stretch could be dropped from transcripts.** After about 10 s of speech without a pause, the transcript is split into a new part. That split used to land in the middle of a word, and the part that began with the rest of the word often came back empty. Splits now land at the quietest moment in the last 2 s before that point, in live transcription, in backfilled audio, and in the 5 s pieces backfill is processed in. In a replay of long LibriSpeech recordings, word error rate went from 8.45% to 3.73% live and from 29.5% to 10.1% for backfill.
- **No more false migration errors at every launch on older databases.** A database whose tags, search and chat-tool schema had already been put in place outside the normal upgrade steps logged four "migration failed" errors on every start. Those upgrade steps are now marked done once the app confirms their tables, columns, indexes and triggers exist (and, on a synced database, that the synced tables are tracked by sync). A step whose schema is really missing still logs the error.
- **People in the room are no longer quoted as you.** When speakers were identified on the microphone, every one of them was labelled as you in AI chat, insights, search snippets and the prompt that tells the AI who is talking. Identified speakers now keep their own labels ("Speaker 2", or the name you gave them) everywhere, including copied and exported transcripts, which now start a new turn when the speaker changes. Renaming a microphone speaker no longer renames the call speaker with the same number.
- **Sync no longer stops when another device is on a newer version.** If a newer build sends changes for a kind of data this build doesn't know yet, those changes now wait on this device until it updates, and everything else keeps syncing. Before, sync stopped receiving changes from every device until the app was updated. A held change that fails to apply no longer holds up the others, and Settings → Sync shows a sync error while any keep failing.
- **Synced libraries are fast to browse again.** Turning sync on rebuilt the database without most of its lookup indexes, so opening a session's transcript or listing sessions by day scanned every row. Turning sync on now keeps them, and a database migration (v18) restores them on libraries that already sync. Nothing is re-synced and no data changes.
- **A model download can no longer run twice at once.** Starting the Parakeet or speaker-model download while the same download is already running is refused instead of letting both write the same temporary file.
- **Edits no longer fail with "database is locked" during a large first sync.** While sync prepares or applies a big backlog, the app's own saves now get a turn between each batch instead of waiting behind the whole backlog.
- **The model picked in the chat bar now runs the actions sent from it.** Summarize, Key Points, Action Items and Meeting Minutes used the AI-actions default even when a different model was picked in the chat bar, so a summary could go to a cloud model after you had switched that chat to a local one. Summaries started from the chat bar, including the title, tags and folder they assign, now use the model picked there; this can switch a summary from a cloud model to a local one. When no model is picked, the pill now reads *Default* and lists which models the chat and action defaults use, and a failed save of your pick shows an error instead of silently keeping the old model.
- **The CPU/GPU Parakeet model on Apple silicon is about 2× faster, and the status popover tells the truth about the accelerator on every platform.** The shipped int8 model's quantized operations have no WebGPU kernels, so under "WebGPU" most of its heavy compute runs on the CPU. On Apple Silicon that measured at half the speed of plain CPU (about 17× vs 33× realtime on an M5 Pro) while the popover said `WEBGPU`, so on macOS that model now runs on the CPU by default (Apple silicon Macs normally use the Neural Engine model; see Changed). On Windows, where the hardware canary measured int8 on WebGPU as clearly faster than CPU, it stays on WebGPU and the popover now says `GPU (WebGPU, partial)`. Otherwise the Accelerator row reads `GPU (WebGPU)`, `CPU`, or `CPU (GPU unavailable)` when the GPU failed to start. WebGPU registration on macOS is now strict as it already was on Windows (an initialization failure falls back to CPU and is reported, never silently), and `YAPSTACK_PARAKEET_ACCEL=webgpu` still forces WebGPU. The model also runs one silent warm-up pass after loading so the first real chunk isn't slowed by cold start. `YAPSTACK_ORT_PLACEMENT=1` logs where ONNX Runtime placed each model's operations, for diagnosing accelerator questions.
- **AI citations no longer show up as raw codes or dead links.** Summaries and chat replies sometimes showed text like `[[seg:89ea3e?]]`, or a pill labelled with a hex code that jumped to the start of the recording. Citations are now read in the shapes models actually write them; a shortened ID or a timestamp is matched to its transcript moment only when the match is certain, and anything that can't be matched is hidden in chat. In notes it's kept as a muted "source unavailable" marker, which links up automatically once that part of the transcript syncs. Opening a note no longer rewrites it in the background, so it can't overwrite an edit made on another device; converted citations are saved with your next edit. Citations in bold text, headings, and quotes in chat now render as timestamp chips, chats across folders no longer print citation codes, and half-typed citations no longer flash while a reply streams. A citation cut in two by bold or italic formatting, or by a line or paragraph break, is left exactly as written, never half-converted or linked to the wrong moment. Pills already saved in notes are not changed yet.
- **Usage analytics no longer include identifiers.** The chat event sent a session's id instead of just the context type, and the dictation event sent the slot's user-chosen name. Both are fixed, and every analytics value is now scrubbed of record ids (UUIDs) and home-directory account names (for example in file paths inside error messages) before it is sent.
- **Full/Max backfill no longer drops the oldest ~15s.** A "Full buffer" rewind previously lost ~15s of the earliest audio to a capacity-proportional safety margin; it now returns the full requested window (the safety margin is a fixed sub-second guard applied only when over-requesting).
- **Backfill no longer bounces the transcript.** Older segments arriving during live transcription no longer jump the viewport; a scrolled-up reader stays put, while the live tail still follows when you're pinned to the bottom.
- **Session-list scroll position is remembered.** Returning from a session to the list restores your scroll position (independently per filter) instead of snapping to the top.
- **Logs "Reveal" button works again.** It now opens the OS file manager on the current log file; it was calling an ungranted permission and silently failing.

## [1.0.0-alpha.12] - 2026-07-04

### Added
- **AI Connections & Profiles.** The single global provider is replaced by reusable **Connections** (a provider's API key + endpoint — OpenAI, OpenRouter, or any OpenAI-compatible server) and **Profiles** (a Connection paired with a specific model). Each AI feature (Chat, AI actions, dictation slots) is assigned a Profile, so different features can use different models. Settings → AI gains Connections / Profiles / Assignments sections with a shared profile picker, cached per-Connection model catalogs, and a Connections-first onboarding step. Existing single-provider settings migrate automatically (keys preserved as Connections). AI errors surface to the user — there is no silent fallback (#63).
- **Live Insights.** A floating always-on-top overlay runs a user-defined LLM extraction against the live session transcript and shows the result while you record. Each Insight has a **Type** (Rolling Summary, Glossary, Action Items, Decisions, Open Questions, Current Topic, or Custom — seeds a starter prompt) and a **Cadence** (Responsive / Balanced / Relaxed / Custom) that decides *when* it refires: it accumulates new speech (word threshold) and fires on a natural pause, bounded by a minimum interval and a maximum-wait liveness backstop. The overlay auto-fits its height to the content (no scrollbar), supports click-through over the area beneath it, and lets you switch the active Insight from its header (#63).
- **Windows build pipeline (experimental, unpublished).** CI now compiles, lints, and tests the entire workspace for `x86_64-pc-windows-msvc` on every PR, and the release workflow builds a Windows NSIS installer + auto-updater artifacts alongside the macOS build. Windows artifacts are canary/pre-release only — not yet published or supported. Windows-specific hardening landed with the pipeline: a single-instance guard (relaunching focuses the running app instead of spawning a second process), working window controls on the custom title bar, a per-platform tray icon, and no console-window flash during dictation. Parakeet on Windows runs on CPU by default with the int8 single-file model; WebGPU acceleration is opt-in via `YAPSTACK_PARAKEET_ACCEL=webgpu` until hardware-validated (#78).

### Changed
- **Per-chat model override** is now stored in a dedicated `chat_context_settings` table; clearing a Connection or Profile cascades to any chat/dictation/Insight that referenced it (with affected items listed in the delete confirmation) so nothing is left pointing at a deleted Profile (#63).

### Fixed
- **Recording indicator is draggable from its entire surface.** Previously only parts of the chrome acted as a drag region (#66).

## [1.0.0-alpha.11] - 2026-05-15

### Added
- **Dictation works during an active session.** Hitting a dictation hotkey while a recording session is in progress now returns the dictated text (paste / clipboard / new-note, per slot config) without disturbing the session. Dictated content stays out of the session transcript: the session's own mic-side processing suspends for the duration of the dictation, with a rising-edge flush that preserves the partial word the user spoke just before triggering the hotkey, and a falling-edge reset that drops the dictation window's audio from session VAD state (#48).
- New `LiveSourceKind` (`session` | `dictation`) routing dimension carried end-to-end on every live-transcription event (segments, status, backfill-complete) and accepted on `start_live_transcription` / `stop_live_transcription` / `get_live_transcription_status`. Two-prong frontend filters (`source_kind` + `session_id`) keep dictation lifecycle from leaking into session UI state and vice-versa (#48).
- New scheduler `JobOrigin::Dictation` priority tier — order is `FinalFlush > Dictation > Live (mic/system round-robin) > Backfill`. Dictation chunks jump the queue past session live chunks. The scheduler is non-preemptive, so a dictation chunk still waits behind any sidecar job already in flight at trigger time (#48).
- **Frontend logs now land in the unified log file and LogsPanel.** A new Tauri-side bridge routes JS `log.error/warn/info/debug` calls, every `console.error` / `console.warn`, uncaught errors, and unhandled promise rejections through the same `tracing` subscriber that handles native logs — so they appear on stderr, in the rolling daily file under `app_log_dir()`, and in LogsPanel alongside Rust output. A "Snapshot" button in LogsPanel captures a JS-heap snapshot on demand, and a 60 s background sampler records process RSS so heap-growth analysis works on macOS where WKWebView doesn't expose `performance.memory` (#44).

### Changed
- The transcription scheduler is now a **long-lived app-level singleton**. It's constructed once at engine init and shared by every live runtime (one session + one dictation concurrently); previously each session built its own scheduler and round-tripped the `TranscriptionClient` back into shared state on stop. `init_transcription_client` is now idempotent on a matching engine/config and returns an explicit "shut down first" error on mismatch — engine swap is an explicit two-step operation. `submit()` returns `Result<Receiver, SchedulerError>` and rejects with `Shutdown` once the scheduler is terminal so racing `Arc<Scheduler>` clones can't enqueue into a dead worker. Backfill-gating is now a per-producer bitmask (`{LiveMic, LiveSystem, Dictation}`) so one runtime clearing its bit while another is mid-utterance can't unblock backfill prematurely (#48).
- `LiveTranscriptionState` is now a two-slot struct (`session`, `dictation`) with explicit `Idle | Starting | Running | Stopping` lifecycle states — same-kind double-start is rejected even during the finalization window, so a stop-then-fast-start can't race the prior task's tail emission (#48).
- **AI chat tool invalidation fires per round, not at end-of-conversation.** Each tool's `execute()` writes to SQLite immediately as the model emits the call, so the UI store needs to reflect those writes as they happen — both for the human (list view) and for the model's `getToolContext()` snapshot on the next round. `useChatMessages.handleSend` now invokes `onToolsExecuted` for the tools that ran in each round at the natural per-round boundary, dropping the previous batched-at-end call. Side effect: a chat that errors after one round still leaves the store consistent with what landed on disk, so the session list won't desync from the DB after a rate-limit / network drop (#52).
- **Dictation volume ducking is now reduce-by-percentage, not set-to-percentage.** Matching Discord and the Windows ducking model, the slider now lowers the *current* system volume by the configured fraction (`current × (1 − amount)`) rather than snapping to an absolute level — quiet starting volumes get gently nudged, loud starts drop further. Existing users' settings are converted in the persist merge (`new = 1 − old`) so effective duck strength is preserved. Setting label and subtext clarify "while dictating" instead of the older generic "while recording" (#49).

### Fixed
- **Double-clicking a chat action (Summarize, Key Points, etc.) no longer fires the action twice.** The `isStreaming` React state guard didn't apply the disabled attribute until the next render, so a fast second click on the same `CommandItem` slipped through and triggered duplicate LLM requests (and could trip OpenAI rate limits when chained). `useChatMessages.handleSend` now bails synchronously via a `useRef` reentrancy guard (#51).
- **Hour-long timestamps now wrap correctly.** Sessions and chat timestamps past 60 minutes render as `1:00:00` / `1:01:00` instead of `60:00` / `61:00`. A third copy of the same buggy formatter inside `AIChatMessage` is replaced with the shared `formatTime` (#43).
- **Right-click actions on transcript segments (Edit / Delete / Hide / Insert into Notes) now take effect immediately during an active recording.** The DB write happened right away, but `refreshViewSessionSegments` early-returned for the live session — so `activeSessionSegments` (the array `NoteDetailView` renders during recording) didn't update until stop. The action looked like a no-op until the session ended (#45).
- **Resize handle no longer shows a stray blue focus outline** (#50).
- **Drag-select on the transcript starts from anywhere in the visible area.** Previously a drag that began on the top or bottom edge of a segment bubble fell through to native text selection and painted a blue highlight. The marquee now starts on any `pointerdown` in the container and promotes after a 6 px movement threshold; sub-threshold clicks still trigger the bubble's `onClick` (a one-shot `onClickCapture` interceptor blocks the synthesized click on a real drag), and active editing controls are exempt so caret/drag-select inside a contenteditable bubble is never clobbered. Marquee rendering also moved off React state, so a drag now performs zero React work per `pointermove` (#60).
- **Live-transcription audio offsets stay correct across device-change buffer swaps.** When the ring buffer was replaced mid-session (e.g. AirPods reconnect), every post-swap chunk's `audio_offset_seconds` was being rewound by however many seconds of wall clock had elapsed inside the loop — a 60-min wall / 58-min audio session was observed landing with `final_lag_secs ≈ 388 s` and all post-swap segments stamped ~6 min behind real session-time. A per-source `audio_offset_anchor_seconds` now advances on every `BufferReplaced`; in-flight rescue chunks and pre-swap unflushed audio are preserved through the swap (with WAV append for `MicOnly` / `SystemOnly`); an in-flight dictation window is rebased into the new buffer's coordinate space rather than dropped; and both rescues are truncated at the earliest dictation boundary so dictated audio can't leak into session content. New `marker = "buffer_replaced_rebase"` info log carries the diagnostic state for after-the-fact analysis (#59).

## [1.0.0-alpha.10] - 2026-05-04

### Fixed
- **Right-click context-menu actions on transcription segments now fire.** Edit / Copy / Insert into Notes / Hide / Delete had been silently no-op'ing — the transcript's drag-select handler was treating menu-item clicks as marquee starts and swallowing the click (#28).

### Changed
- **Settings → General footer rebranded** (#29).

## [1.0.0-alpha.9] - 2026-05-03

### Added
- **Auto-failover on device change** — the device picker now reflects the OS state in real time. When AirPods drop, a USB mic is unplugged, or the user changes the system default in Settings, capture automatically rebinds the affected Stream to the new system default and shows a transient toast naming the new device ("Switched mic to MacBook Pro Microphone"). System-audio loopback follows the default output (and the alerts/UI route) the same way. `Mixed` capture stops both Sources fail-fast if either can't be recovered (#25).
- New Tauri event `devices-changed`. The frontend replaces its cached device list and reconciles the persisted `selectedMicDeviceId` when its device disappears. The broker re-emits this event whenever the device list changes *or* any system default flips, so the FE store's `is_default` flags always reflect the current OS state without a second listener (#25).
- Fourth Core Audio property listener for `kAudioHardwarePropertyDefaultSystemOutputDevice` (the alerts/UI route), distinct from the media output selector (#25).
- `RestartTarget::FollowDefault` mode for `restart_mic`/broker-driven failover. Probes the new system default *first*, then falls through to stored id/name. The watchdog path keeps `PreserveBinding` (stored id first) for stream-error / write-pos-stall recovery (#25).
- **Multi-color highlights in the note editor.** Yellow, green, blue, purple, red palette themed for both light and dark; pick from the highlight dropdown in the toolbar or selection bubble. Highlights re-theme automatically — they're stored as CSS variable references that resolve per theme at render time (#26).
- **Heading dropdown shows the current level.** The heading button reads "H1" / "H2" / "Normal" and the active row inside the dropdown is highlighted (#26).
- **Selection bubble menu is scoped to inline marks** — bold, italic, underline, strike, code, highlight, link. Block-level formatting (headings, lists, blockquote, code block) lives in the static toolbar, matching Notion / Linear / Novel conventions (#26).
- **Static toolbar adds Link and Code Block buttons.** Multi-line fenced ` ``` ` code blocks were already supported by the input rule and round-trip through markdown; the toolbar now exposes them alongside an explicit Link control (#26).
- **Pasting markdown with fenced code blocks parses correctly.** When a paste's plain-text payload contains a ` ``` ` fence and there's no rich HTML alternative on the clipboard, the paste is parsed as markdown — so copying a code block out of a terminal, GitHub issue, or markdown file lands as a real code block instead of a flat string (#26).

### Changed
- The Rust audio crate's listener path moved from `AtomicBool` flag-polling to a runtime-agnostic `DeviceEventSink` consumed by an always-on Tauri-side broker. The broker debounces bursty Core Audio events in a 250 ms window and gates restarts on `kAudioDevicePropertyDeviceIsAlive`, replacing the previous unconditional 200 ms `thread::sleep` workaround for the AirPods/Bluetooth revert window (#25).
- Dropped the defensive ~30 s name-comparison drift poll inside the live-transcription loop. Device changes flow exclusively through the broker now; the missed-event safety net is no longer needed (#25).
- `stream-health` event payload now carries `bound_device_name` so the FE can render device names in auto-failover toasts (#25).
- Promoted broker decisions (debounce flush, failover routing source/target, same-device rebind warnings) to `info`/`warn` level so the failover chain is visible in default-level logs without enabling `RUST_LOG=debug` (#25).
- **Toolbar and bubble-menu active states are reactive and visible.** Buttons re-render on selection changes (via `useEditorState`) and gain an accent underline when their mark or block is active, so cases like "bold persists on a new line" are obvious (#26).
- **Sidebar shortcut moved from ⌘B to ⌘\\ (Notion convention)** so it stops fighting TipTap's bold binding inside notes. Both shortcuts now work as intended; existing custom rebinds are preserved (#26).
- **In-app shortcuts can fire while typing in a note.** Command palette (⌘K), sidebar (⌘\\), settings (⌘,), filter switches (⌘1/⌘2), new note (⌘N), stop recording (⌘.), toggle chat (⌘J), and pin (⌘D) now work with editor focus. Escape and ⌘⌫ still defer to the editor (#26).
- **Selection bubble menu stays inside the editor.** Floating UI's flip/shift now use the editor's contenteditable as the boundary, so the bubble can no longer land on the static toolbar above or the floating chat bar below; it also renders at `z-50` so it always sits above other floating UI (#26).

### Fixed
- cpal's runtime-allocated loopback aggregate (`com.cpal.LoopbackRecordAggregateDevice`) no longer appears in the input-device picker. The aggregate is a private cpal implementation detail used for system-audio loopback; it leaked into in-process device enumeration despite being flagged private to System Settings, and selecting it as a microphone crashed capture with "stream type not supported." Filtered at enumeration time and additionally rejected by `start_mic` as defense-in-depth (#25).
- `device_liveness` (formerly `is_device_alive`) now actually gates broker-driven restarts on macOS. The previous `strip_cpal_prefix` helper expected `"CoreAudio:"` (CamelCase), but cpal's `HostId::Display` lowercases — the real prefix is `"coreaudio:"`. Since the helper was a no-op for every real device id, the AirPods-revert IsAlive gate had been bypassing every gate-check since this code shipped (#25).
- Broker-driven Mic failover now actually moves to the new default. The old probe order (stored-id → stored-name → default) caused the live loop to silently re-bind to the *previous* device whenever it was still alive — exactly the symptom users hit when plugging into a Thunderbolt dock that brings a new audio interface online while the laptop's built-in mic stays present (#25).
- Devices with empty names are filtered from the picker so the dropdown can't render a confusing blank entry (#25).
- **Explicit microphone disappearance now fails over to the system default.** The broker's explicit-pick liveness check used a single boolean that fail-opened on "couldn't tell" — an unplugged USB mic that was missing from the device list still reported `alive=true`, so subsequent `DefaultInputChanged` events were silently dropped. Replaced with a tri-state `DeviceLiveness` (`Alive`/`Dead`/`Absent`/`Unknown`); the explicit-pick branch now only skips failover on `Alive` (#25).
- **Broker-driven `FollowDefault` restart now correctly updates `bound_is_default`.** Previously the flag was preserved verbatim across restart, so an explicit pick that disappeared and successfully fell over to the system default still flagged the binding as "explicit" — future default changes were silently ignored. The flag is now derived from "did the post-restart bind id match the resolved default?" (#25).
- **Mid-stop device-change events can no longer race the live-transcription final flush.** The broker's direct-restart fallback used inbox-presence to decide between routing through the live loop and calling `AudioManager::restart_*` directly. `stop_live_transcription` clears the inbox before the loop's final flush completes, so a device-change in that window would replace the ring buffer while the loop was still extracting at snapshotted stop positions. Added a separate `LiveSessionPresent` flag the spawned task clears only after scheduler shutdown, and routing now consults it (#25).
- **`devices-changed` is now re-emitted on any default-device change**, not just on `DeviceListChanged`. Prevents stale `is_default` flags in the FE store when only the system default flips (e.g. user picks a different mic in System Settings) (#25).
- **Note checklist checkboxes are themed and aligned.** Checked state uses the accent color with a contrast checkmark and a focus-visible ring; the checkbox aligns with the first line of text and stays aligned across wraps (#26).

### Removed
- `AudioManager::{mic_default_changed, system_audio_default_changed, device_list_changed, mic_input_drifted, system_audio_output_drifted, live_default_input_name, live_default_output_name}` and `DefaultDeviceWatcher::take_change` — superseded by the event-driven sink path (#25).

## [1.0.0-alpha.8] - 2026-05-02

### Added
- **Dictation volume ducking (macOS).** Opt-in setting on the Dictation tab lowers the system output volume to a configured target (default 20%) while a dictation is recording, then restores it the moment recording ends. Only ever lowers — never raises — so a quieter starting volume isn't bumped up. Tracks the *device* you started ducking, so swapping outputs mid-dictation (AirPods connect, USB DAC unplug) restores the original device rather than leaving it stuck at the ducked level. No-op on Windows / Linux (#22).

### Changed
- **Backfill no longer starves live transcription.** Long backfill jobs are now sliced and yield to live work at the sidecar. Live audio keeps up with real time even when a fresh session is rewinding into a full 5-minute backfill window (#20).
- **Stopping a live session is now a clean cut-off.** When you press stop, the loop snapshots the audio boundary at that instant plus a short tail grace, finalizes whatever's inside, and ignores anything captured after. The final transcript and WAV no longer drift based on host load (#20).
- **Session WAV uses the right sample rate** for the configured capture source (`MicOnly`, `SystemOnly`, or `Mixed`) rather than always preferring whichever buffer happened to exist (#20).
- **Live-status diagnostics:** the slow-sidecar indicator now reports preserved-drain backlog (audio queued behind inference) instead of the old head-drop counter, which implied audio was being discarded. Audio is now preserved through catch-up; the new fields show how far behind the live tier is (#20).
- **Repository now follows the `AGENTS.md` convention** for AI-assistant instructions. `CLAUDE.md`, `.github/copilot-instructions.md`, and `.cursor/rules/main.mdc` are now thin stubs pointing at the canonical `AGENTS.md`. New documentation routing under `docs/INDEX.md`, `docs/GLOSSARY.md`, `docs/AGENT_GUIDE.md`, `docs/LINEAR_TICKETS.md`, and `docs/adr/`. CONTRIBUTING.md restructured for both human and AI contributors with Quickstart, Definition of Done, and Verification commands sections.
- **Internal sidecar crate renamed** `yapstack-sidecar` → `yapstack-transcription-sidecar` to make room for additional sidecar workers (e.g. embeddings) without naming ambiguity. No user-visible behaviour change; build scripts are now `scripts/build-sidecars.sh` (wrapper) and `scripts/build-transcription-sidecar.sh` (#21).

### Fixed
- **Session MP3 export no longer silently downsamples.** A 48 kHz capture exported at 64 kbps is now written at 48 kHz; previously LAME's auto-rate selection dropped it to 22.05 kHz, leaving the audio file and the database disagreeing on sample rate (#20).
- **"Processing prior audio" divider** in the chat now sits at the actual backfill→live boundary instead of being pinned to the bottom of the transcript. As the rewind buffer streams in, the divider slides up into the right place (#19).
- **Lag metric is no longer overstated** when backfill chunks arrive after live chunks. The reported lag tracks the maximum completed audio offset rather than overwriting on every chunk, so a late backfill chunk for older audio can't pull the counter backwards and inflate the displayed lag (#20).
- **"Backfill in progress" affordance clears immediately** when there's nothing to backfill (resume, empty buffer, or a backfill request that the ring buffer can't honor). Previously the badge could stay stuck for the entire session (#20).
- **Transcription engine self-heals after a wedged shutdown.** If the engine fails to release cleanly when stopping a session (rare; happens when the sidecar hangs past the 5-minute drain ceiling), the app now resets engine state and re-runs auto-setup before the next action instead of leaving the next session to fail with `NotInitialized` (#20).
- **Dev sidecar mirror now survives `cargo` rebuilds.** Local development could leave the feature-rich sidecar binary clobbered by a feature-poor `cargo build` rebuild, breaking subsequent `pnpm tauri dev` runs (#18).

## [1.0.0-alpha.7] - 2026-04-30

### Added
- Folder auto-recommendation: when keywords from a folder's name, description, or tags on sessions previously filed under it appear in the live transcript, the top folder surfaces inline above the session view as a "Recommended" pill. Click the pill to confirm "Add to {folder}", pick a different folder from the full list, or dismiss. Single-folder workspaces show inline accept/dismiss instead of a dropdown (#17).
- Default dictation slots for new users: "Clean & Focus" (Ctrl+Shift+C) and "Engineer" (Ctrl+Shift+X) AI post-processors alongside Raw Dictation (now bound to Ctrl+Shift+D). Existing users' configured slots are untouched (#17).
- Mid-session folder picker: the session header actions dropdown renders during recording with a Folders submenu, so a session can be filed without stopping it (#17).
- "Show audio file" action on dictation history entries (icon button + context-menu item) — reveals the WAV/MP3 in Finder, matching the existing session affordance (#17).
- Mic-only clarification in the Dictation settings header so users know dictation never captures system audio (#17).

### Changed
- Rewind dropdown supports short buffers: the "Full buffer" action now honors any available backfill — including sub-30-second and sub-second amounts — rather than gating on hardcoded steps. Sub-second precision is preserved end-to-end (#16).
- Engine and capture status now surface only via the title-bar status dot. The centered "Loading transcription engine…" banner in the main content area is gone. The dot pulses amber during downloading/initializing and is steady green only when actually capturing (#17).
- Mid-session context menu replaces the disabled "Delete" with a destructive "Stop recording" entry so users have an actionable path forward instead of a silently disabled item (#17).
- Rebinding a shortcut to a key already used by another shortcut (or dictation slot) now rejects with a toast naming the conflicting owner. Previously the new binding silently stole the key from its prior owner (#17).
- Updater install progress bar is strictly monotonic. Repeated `Started` events and out-of-order chunk callbacks no longer pull the bar backward; sub-1% chunks no longer trigger redundant re-renders. The same guard applies to the model-download progress (Whisper / Parakeet / Sortformer fetch) (#17).

### Fixed
- Auto-suggested folder no longer keeps surfacing other folders after the user has already filed the session. Acceptance and override are now one-shot for the session; dismiss stays per-folder so the next-best match can still surface if the user keeps rejecting picks (#17).

## [1.0.0-alpha.6] - 2026-04-30

### Fixed
- Voice dictation: random/garbled characters when copying transcripts via `pbcopy` on macOS — `LC_CTYPE` is now forced to `UTF-8` when invoking `pbcopy` so multibyte output round-trips correctly (#15).
- CI: install `cmake` before the Rust build so whisper.cpp configures cleanly.
- CI: pass `-march=native` so whisper.cpp detects `i8mm` on Apple Silicon runners.
- CI: stub `libwebgpu_dawn.dylib` placeholder alongside the existing ONNX Runtime placeholders.

## [1.0.0-alpha.5] - 2026-04-28

First public alpha release.

### Added

- Real-time mic + system audio capture with always-on 5-minute ring buffer.
- Whisper transcription engine (Metal-accelerated on Apple Silicon, broad language support).
- Parakeet TDT v3 transcription engine via parakeet-rs + ONNX Runtime, with int8 variant + WebGPU acceleration on Apple Silicon.
- Sortformer speaker diarization (Parakeet only).
- Per-source VAD (Silero V5), hallucination filtering, two-tier prompt context, prompt decay.
- Stream health monitoring with auto-restart (up to 3 attempts).
- Voice dictation: multiple slots, hold/toggle modes, per-slot AI processing prompts, paste/copy/note actions, history grouped by day.
- Per-session AI chat with multi-turn tool calling (10 tools: rename, pin, save-to-notes, tag, folder, search, etc.).
- Tiptap rich-text notes editor with version history.
- Folders + tags + Cmd-K search across sessions, notes, and segments.
- Privacy-first analytics via Aptabase (no transcript content tracked).
- macOS desktop integration: system tray, recording indicator overlay, customizable global shortcuts.
- Custom audio playback protocol with seeking and 0.5×–2× playback speeds.

### Platform support

- macOS (Apple Silicon): officially supported.
- macOS (Intel): best-effort.
- Windows: experimental — local builds only, no official CI/CD artifacts.
- Linux: not yet supported.
