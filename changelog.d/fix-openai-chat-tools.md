### Fixed

- Chat with OpenAI models can use YapStack's tools again (finding sessions, renaming, tagging, filing into folders). OpenAI's current models only call tools through its Responses API, so chats that use an OpenAI account now go through it. OpenRouter, local servers and custom servers are unchanged. If OpenAI rejects a request, the chat shows the error; YapStack never switches to another provider or model.
