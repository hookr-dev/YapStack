### Added

- Anthropic (Claude) and Google Gemini are now providers you can connect with an API key, next to OpenAI and OpenRouter.

### Changed

- Connecting a provider starts from a gallery grouped by where your text goes: cloud accounts first as tiles with their logos, then Ollama, LM Studio and llama.cpp with whether each is running on this computer right now, then any other OpenAI-compatible server.
- Connect links straight to each provider's key page, and if you paste a key that belongs to another provider ("This looks like an Anthropic key"), it offers to connect that one instead. It never sends a key to a provider you didn't pick.
