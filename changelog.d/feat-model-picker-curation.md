### Changed

- The model picker shows a short list instead of everything a provider reports. Each cloud provider opens on a few recommended models with readable names; dated snapshots and older models sit in a folded "Older models" group, and models YapStack doesn't name sit in "More models". Embedding, speech, image, moderation and realtime models are left out, because they can't write text.
- The picker keeps one size, with Favorites and each provider on the left. Search looks across every provider at once. Star a model to keep it in Favorites; the picker opens there.
- Each provider has a Models dialog (from its ⋯ menu or the picker): star models, hide ones you never use, or add a model by its id.
- After Connect, the "Use it" step sets the default model and the model for AI actions, dictation AI rewrite and Live insights, each with a Test button.

