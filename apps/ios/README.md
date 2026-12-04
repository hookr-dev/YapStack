# YapStack iOS

The iOS app and its dictation keyboard. The plan is in [`docs/plans/ios-mobile.md`](../../docs/plans/ios-mobile.md).

`project.yml` is the source of truth. The Xcode project, Info.plists and entitlements are generated from it and are not committed.

```bash
brew install xcodegen
cd apps/ios
xcodegen generate
open YapStack.xcodeproj

# Shared logic (App Group handoff, dictation mailbox): runs on the Mac host
cd Packages/YapCore && swift test

# Unsigned device build
xcodebuild -project YapStack.xcodeproj -scheme YapStack \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build
```

Requires Xcode 26 with its first-launch components installed (`sudo xcodebuild -runFirstLaunch`).

## Layout

- `YapStack/`: the main app. It owns the microphone, transcription (FluidAudio) and AI cleanup.
- `YapKeyboard/`: the keyboard extension. It has no microphone access and a ~50–60 MB memory budget, so it never loads a model. It opens the app with `yapstack://dictate`, then inserts the result the app leaves in the App Group container.
- `Packages/YapCore/`: Swift code shared by every target.
