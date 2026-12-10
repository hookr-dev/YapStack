# UI capture

Screenshots of the real keyboard and the app in fixed states, for design review. Nothing here ships: the keyboard's hook is compiled out of Release, and the host app and tests aren't part of the YapStack scheme.

```sh
scripts/ui-capture/capture.sh <out-dir> ["iPhone 17 Pro" ...]
python3 scripts/ui-capture/contact_sheet.py <out-dir>/shots <out-dir>/sheets
```

`capture.sh` builds the `YapUICapture` scheme once. Then, for each device type, one simulator at a time, it does the following:

1. Creates or reuses a simulator named `YapCapture <device> <runtime>` on the newest iOS runtime installed.
2. Installs YapStack (which carries the keyboard) and the capture host.
3. Adds the keyboard with Full Access through Settings.
4. Runs the keyboard and app captures in light, then in dark.
5. Shuts the simulator down.

The device types default to iPhone SE (3rd generation), iPhone 17 Pro and iPhone 17 Pro Max. Set `APPEARANCES`, `TESTS` (`keyboard`, `safari`, `app`, all three by default, or `alternates`, which holds Apple's `.com`, `.`, `/` and `@` keys and records what each offers, `returnkeys`, which shoots Apple's return key for every return key type, or `tryout`, which opens Settings › Keyboard › Try the keyboard with `-tryoutVariant 1` and shoots each kind of field as its › button steps through them), `CAPTURE_HOSTS`, `CAPTURE_ORIENTATIONS`, `CAPTURE_STATES` or `CAPTURE_SCREENS` to narrow a run. Set `SKIP_BUILD=1` to reuse the last build. A failed test run doesn't stop the rest of the matrix, but `capture.sh` exits non-zero at the end, and an interrupted run still shuts its simulator down.

## How the keyboard gets into a state

- `YapKeyboard/Harness/KeyboardHarness.swift` is debug-only, and starts from a constructor in `KeyboardHarnessLoader.m`. It registers a Darwin notification for each seed: `dev.yapstack.harness.seed.<name>`.
- A test posts that notification. The keyboard on screen then resets its `KeyboardState` and applies the seed. No microphone, recognizer or network is involved.
- Once the seed is applied, the keyboard posts `dev.yapstack.harness.applied.<name>`. The test fails, and skips the shot, if that doesn't arrive within three seconds.
- The seed table is `KeyboardSeed.all`. Its names are shared with the tests through `KeyboardSeedNames.swift`.
- `switchToCompact` and `switchToTyping` change the face the way the face key does, so the choice persists into the next appearance.
- After each seed, and on every layout, the keyboard logs its geometry under the `dev.yapstack.harness` subsystem. This covers the view, its safe-area insets, the hosting view and the superview chain up to the window. `capture.sh` saves that log as `logs/geometry-<device>-<appearance>.log`.

## Hosts

`UICapture/Host` is a plain app with one focused field. It's chosen with `-host`:

- `message`: a chat-style text view;
- `notes`: a full-screen text view with a formatting toolbar as its input accessory, as Notes has;
- `search`: a search bar;
- `websearch`: a text field for a web address or a search, as a browser's address bar has;
- `searchfield`: an empty web search field asking for Search, which greys its return key until it has text;
- `url`: a URL field;
- `email`: an email field;
- `numberpad`, `decimalpad`, `asciinumberpad`: empty digit fields;
- `returnkey`: a text field holding text, with the return key type given by `-returnKeyType`.

Each pass also shoots Apple's keyboard in the same host, for reference. Apple's accessibility tree is saved in both orientations, and ours in the idle state, so the two keyboards' key frames can be compared.

## Shots

Shots are named `<group>__<state>__<host>__<device>__<appearance>__<orientation>.png`. The contact sheets group them three ways:

- one sheet per host and device, with light and dark side by side;
- one sheet per device and appearance, with the hosts side by side;
- the app screens, light over dark.
