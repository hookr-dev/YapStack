### Changed

- AI setup is simpler: choose a provider and a model; profiles are gone. One model picker, with search, is used everywhere you choose a model, and it says whether a model runs on this computer or is sent to a provider.
- Settings → AI now has a Models section: one default model, plus optional defaults for AI actions, dictation AI rewrite and live insights, each with a Test button.
- An Insight that had no model now uses the default model instead of failing. AI actions with no model of their own now follow the default model too.
- Removing a provider no longer clears the choices that used it. They show as Unavailable until you pick another model or connect the same provider again at its standard address. A different server can't take the old one's name while anything still uses it, so nothing is silently sent elsewhere.
- Going back to an earlier version after this update isn't supported: its AI settings can't read the new format.
