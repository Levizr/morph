# llama-chat

A native Morph chat window backed by [llama.cpp](https://github.com/ggml-org/llama.cpp) and a local GGUF model. Tokens are appended to the UI one by one from a C++ worker thread; nothing is sent to a server. Your messages sit on the right, assistant replies on the left.

## Screenshots

| | |
|---|---|
| ![llama-chat screenshot 1](screenshots/screenshot-1.png) | ![llama-chat screenshot 2](screenshots/screenshot-2.png) |
| ![llama-chat screenshot 3](screenshots/screenshot-3.png) | ![llama-chat screenshot 4](screenshots/screenshot-4.png) |

## Setup

Requires `curl`, `tar`, `python3`, and a built `morph` binary. No CMake build is needed.

```sh
./scripts/setup-llama.sh
```

The script downloads the CPU release bundle `llama-b12845-bin-ubuntu-x64.tar.gz` and copies its shared libraries into `native/lib/`. It also fetches the seven headers from the same release tag into `native/include/` and `native/ggml/include/`. Both directories are gitignored, and re-running the script is safe.

For a model, the script links `models/qwen2.5-0.5b.gguf` to the GGUF blob already stored by Ollama's `qwen2.5:0.5b` when available, so this machine downloads no model. On a machine without that blob, it downloads a GGUF as a fallback. To force a different model, set `MORPH_LLAMA_MODEL` to any GGUF path before running setup or launching the app. To use a different release, set `LLAMA_RELEASE` to another llama.cpp tag; headers and libraries must come from the same tag.

## Build and run

```sh
/path/to/morph build --no-upx
LD_LIBRARY_PATH=native/lib /path/to/morph run
```

The production binary also carries an rpath to `native/lib`, so `LD_LIBRARY_PATH` is usually only needed for dev mode.

## Controls

- Type into the field and press **Enter** or click **Send**.
- **Stop** cancels generation and keeps the partial reply.
- **Clear** resets the transcript and the model's chat history.
- Model load and generation status appear in the header.

## How it works

- `src/native.cpp` loads the model once, formats prompts with `llama_chat_apply_template`, and decodes tokens on a detached thread using the llama.cpp C API.
- Each decoded token is pushed immediately into Morph shared state through `appendToken()` / `finishReply()` calls generated in `morph/api.h`; shared setters are mutex-protected, so the worker thread never touches UI nodes directly.
- `src/ChatStore.mx` owns the transcript, streamed reply, busy flag, and status string. `src/App.mx` renders them and drives the native bridge.
- The native build flags live in `morph.config.json` (`native.include_dirs`, `library_dirs`, `libraries`, and an rpath).

## UI preview

`preview.html` is a static copy of the same layout with sample messages. Open it in a browser to check the look without building the native app.

## Verification

```sh
/path/to/morph check
/path/to/morph build --no-upx --self-test
./.morph/bin/release/llama-chat --morph-self-test
```

A GUI smoke test under an X server: launch, type a prompt, press Enter, and confirm tokens appear progressively.
