# Run AI on this computer (Ollama, LM Studio, llama.cpp)

YapStack can use a model server running on your own computer for chat, AI actions, dictation AI rewrite and live insights. Nothing you send it leaves the computer, and you don't need an account or a key.

Settings → AI lists Ollama, LM Studio and llama.cpp as providers. Each one shows **On this computer**, so you can tell at a glance that its requests stay local. A cloud provider shows **Sent to** and the account name instead.

## Connect a local server

1. Start the server (see below) and load a model.
2. Open **Settings → AI** and press **Connect** on its row.
3. YapStack looks for the server at its usual address and lists its models. If the server answers, it's connected and turned on.
4. In the **Use it** step, pick the **Default model**. Chat and every AI feature use it unless you choose another model for that feature.

If your server runs on a different port or on another machine, open **Advanced** in the Connect dialog and change the address before you press Connect.

| Server | Usual address |
|---|---|
| Ollama | `http://127.0.0.1:11434/v1` |
| LM Studio | `http://127.0.0.1:1234/v1` |
| llama.cpp (`llama-server`) | `http://127.0.0.1:8080/v1` |

Any other server that speaks the OpenAI API (vLLM, for example) works through **Custom server**. Enter its address, and its key if it needs one.

## Ollama

Install Ollama from [ollama.com](https://ollama.com), then pull a model:

```
ollama pull llama3.1
```

Ollama runs in the background once it's installed. The model id YapStack shows is the Ollama tag, such as `llama3.1`.

## LM Studio

Download a model in LM Studio, load it, and start the local server from the Developer tab. YapStack lists every model the server has loaded.

## llama.cpp

Install it (`brew install llama.cpp` on macOS, or build it from [github.com/ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp)), download a GGUF model from Hugging Face, and start the server:

```
llama-server -m /path/to/model.gguf -c 8192 --jinja --host 127.0.0.1 --port 8080
```

- `--jinja` turns on the model's chat template, including tool calls. Without it, chat works but YapStack's tool actions (rename a note, save to notes, pin) don't run.
- `-c 8192` is enough context for most transcripts. Raise it for long sessions if the model supports it.

## Choosing a model

Tool actions in chat need a model whose chat template supports tool calls, such as Qwen2.5-7B-Instruct, Llama-3.1-8B-Instruct or Mistral-Nemo-Instruct. A Q4_K_M quant is a good start on Apple Silicon.

For dictation AI rewrite, a smaller model answers faster. Pick it on the slot in **Settings → Dictation**, or set **Dictation AI rewrite** under **Settings → AI → Models**.

## Turning a provider off

The switch on a provider's row turns it off without removing it. Its address and model list stay, and any feature set to one of its models shows **Unavailable** until you turn it back on or pick another model. YapStack never quietly switches that feature to a different provider.

## When something goes wrong

The provider's row shows its status, and the Connect dialog says what failed:

- **Can't reach 127.0.0.1:11434. Is Ollama running?** The server isn't running, or it listens on a different port. Start it, or change the address under Advanced, then press **Try again**.
- **… didn't answer like an OpenAI-compatible server.** Something answered at that address, but not with a model list. Check that the address ends in `/v1`.
- **… took too long to answer.** The server is busy, often while it loads a model. Wait and try again.
- **Chat works but tool actions never run.** The model's chat template doesn't support tool calls, or `llama-server` is missing `--jinja`. Try another model from the list above.
- **Answers are slow.** Try a smaller model or a smaller quant (Q4_K_M → Q3_K_M), and check that GPU acceleration is on (Metal on macOS, CUDA on Linux and Windows).

To check a provider again later, open its row's menu and choose **Test**.
