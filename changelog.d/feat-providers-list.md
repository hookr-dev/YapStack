### Changed

- Settings → AI now lists every provider YapStack supports, including Ollama, LM Studio and llama.cpp on this computer. Press Connect on a row: YapStack lists the provider's models to check the key or the server, says plainly what went wrong if it can't ("Key rejected", "Can't reach 127.0.0.1:11434. Is Ollama running?"), and saves nothing until it works.
- After a provider connects, a "Use it" step lets you pick the default model straight away.
- Each provider shows where its requests go ("On this computer" or "Sent to OpenAI") and a status line, and has an on/off switch, Test, Rename and Add another account. Turning a provider off keeps its key, and anything set to one of its models shows as Unavailable instead of quietly switching to another provider.
- The local AI guide (docs/LOCAL_LLM.md) is rewritten for the new Connect flow.
