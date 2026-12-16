# Fixtures

- `level-vectors.json`: the level vectors every platform's level helper must reproduce.
- `model-resolver-vectors.json`: a verbatim copy of the desktop resolver's vectors (`apps/desktop/src/lib/model-resolver-vectors.json`, from `feat/settings-refresh`). `ModelResolverTests` checks the Swift resolver against every case. Copy the file again when the desktop's changes.
- `model-catalogue-vectors.json`: a verbatim copy of the desktop catalogue's vectors (`apps/desktop/src/lib/model-catalogue-vectors.json`). `ModelCatalogueTests` checks the Swift catalogue rules and search ranking against every case. The catalogue data itself is `Sources/YapCore/Resources/model-catalogue.json`, a verbatim copy of `apps/desktop/src/lib/model-catalogue.json`; when both apps are in one checkout, `ModelCatalogueTests` fails if either copy drifts. Copy both files again when the desktop's change.
- `dictation-slots.json`: the desktop's default dictation slots (`DEFAULT_DICTATION_SLOTS` in `apps/desktop/src/stores/appStore.ts`). Prompts are stored as SHA-256 hashes to keep the file small. `DictationSlotTests` checks `DictationSlot.defaults` against it.

- `retired-prompts/`: built-in prompts that earlier builds shipped, verbatim (no trailing newline). `DictationSlotTests` and `AISettingsTests` use them to check that a saved slot still holding one is upgraded. When a built-in prompt changes, save the old text here and add its SHA-256 to `DictationSlot.retiredPromptSHA256`.

## Regenerating `dictation-slots.json`

When the desktop's default slots change, export them again from a checkout with the desktop's dependencies installed:

```bash
cd apps/desktop
YAPSTACK_SLOT_FIXTURE="$PWD/../ios/Packages/YapCore/Tests/Fixtures/dictation-slots.json" \
  pnpm exec vitest run --dir ../ios/Packages/YapCore/Tests/Fixtures
```

`export-dictation-slots.test.ts` only runs this way; the desktop's own test run never collects it. Add `YAPSTACK_SLOT_PROMPTS=<path>` to also write the full prompts, then copy any changed prompt into `Sources/YapCore/Settings/DictationSlotPrompts.swift` and run `swift test`.
