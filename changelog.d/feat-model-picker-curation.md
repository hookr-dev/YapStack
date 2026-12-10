### Changed

- The model picker shows a short list instead of everything a provider reports. OpenAI opens on GPT-6 Luna (the default), GPT-6.1 Terra, GPT-6.2 Sol and GPT-6.2 Astra; OpenRouter on Claude Haiku 5.5 (the default), Claude Sonnet 5.5, GPT-6 Luna, GPT-6.2 Sol, Gemini 4 Hydrogen and Gemini 4 Neon. Older models sit in a folded "Older models" group, newest first, and models YapStack doesn't name sit in "More models". Embedding, speech, image, moderation and realtime models, and models that only work through another API, are left out.
- The picker keeps one size, with Favorites and each provider on the left. Search looks across every provider at once. Star a model to keep it in Favorites; the picker opens there.
- Each provider has a Models dialog (from its ⋯ menu or the picker): star models, hide ones you never use, or add a model by its id.
- After Connect, the "Use it" step sets the default model and the model for AI actions, dictation AI rewrite and Live insights, each with a Test button.
- Providers are drawn with their own logo marks (OpenAI, OpenRouter, Ollama, LM Studio) in the picker, the provider list and Connect. llama.cpp, custom servers and a second account of the same provider get a letter tile, so no two providers look alike. Hover a provider in the picker to see its status; a red dot means it needs attention, and says why.
