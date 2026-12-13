### Fixed

- When a dictation slot's AI rewrite fails, you now see it. The dictation bubble says "AI failed · pasted as spoken" (or copied, or saved), gives the reason, such as a rejected API key, an unreachable server, a missing model or a timeout, and offers "Open provider" to go straight to AI settings. Your words are still delivered as spoken, and YapStack never tries a different provider. The dictation history no longer marks these entries as AI-processed.
