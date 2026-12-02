#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
NATIVE_DIR="$ROOT/native"
LIB_DIR="$NATIVE_DIR/lib"
MODEL_DIR="$ROOT/models"
RELEASE_DIR="$NATIVE_DIR/release"
ARCHIVE="$NATIVE_DIR/llama-release.tar.gz"
LLAMA_RELEASE="${LLAMA_RELEASE:-b12845}"
ASSET="llama-${LLAMA_RELEASE}-bin-ubuntu-x64.tar.gz"
ASSET_URL="https://github.com/ggml-org/llama.cpp/releases/download/${LLAMA_RELEASE}/${ASSET}"
HEADER_URL="https://raw.githubusercontent.com/ggml-org/llama.cpp/${LLAMA_RELEASE}"
MODEL_LINK="$MODEL_DIR/qwen2.5-0.5b.gguf"

mkdir -p "$LIB_DIR" "$MODEL_DIR"
rm -f "$NATIVE_DIR/llama.cpp.tar.gz"

if [[ ! -f "$LIB_DIR/libllama.so" ]]; then
    echo "downloading $ASSET"
    rm -rf "$RELEASE_DIR" "$ARCHIVE"
    mkdir -p "$RELEASE_DIR"

    for attempt in 1 2 3; do
        if curl -fL --http1.1 --retry 5 --retry-all-errors \
            --output "$ARCHIVE" "$ASSET_URL"; then
            break
        fi
        rm -f "$ARCHIVE"
        if [[ "$attempt" == 3 ]]; then
            echo "could not download llama.cpp release" >&2
            exit 1
        fi
    done

    tar -xzf "$ARCHIVE" -C "$RELEASE_DIR"
    find "$RELEASE_DIR" \( -type f -o -type l \) -name '*.so*' \
        -exec cp -a {} "$LIB_DIR/" \;

    for library in "$LIB_DIR"/*.so.*; do
        [[ -e "$library" ]] || continue
        link="${library%%.so.*}.so"
        ln -sfn "$(basename "$library")" "$link"
    done

    rm -rf "$RELEASE_DIR" "$ARCHIVE"
fi

for header in \
    include/llama.h \
    ggml/include/ggml.h \
    ggml/include/ggml-alloc.h \
    ggml/include/ggml-cpu.h \
    ggml/include/ggml-backend.h \
    ggml/include/ggml-opt.h \
    ggml/include/gguf.h
do
    target="$NATIVE_DIR/$header"
    if [[ ! -f "$target" ]]; then
        mkdir -p "$(dirname "$target")"
        curl -fL --retry 5 --retry-all-errors \
            --output "$target" "$HEADER_URL/$header"
    fi
done

if [[ -n "${MORPH_LLAMA_MODEL:-}" ]]; then
    echo "model from MORPH_LLAMA_MODEL: $MORPH_LLAMA_MODEL"
else
    BLOB="$(python3 - <<'PY'
import json
import os

root = os.path.expanduser("~/.ollama/models")
manifest = os.path.join(root, "manifests", "registry.ollama.ai", "library", "qwen2.5", "0.5b")
if not os.path.isfile(manifest):
    raise SystemExit(0)
with open(manifest, encoding="utf-8") as handle:
    data = json.load(handle)
for layer in data.get("layers", []):
    if layer.get("mediaType") != "application/vnd.ollama.image.model":
        continue
    digest = layer.get("digest", "").split(":", 1)[-1]
    blob = os.path.join(root, "blobs", "sha256-" + digest)
    if os.path.isfile(blob):
        print(blob)
        break
PY
)"
    if [[ -n "$BLOB" ]]; then
        ln -sfn "$BLOB" "$MODEL_LINK"
        echo "model linked from Ollama: $BLOB"
    elif [[ ! -s "$MODEL_LINK" ]]; then
        echo "no local model found; downloading Qwen2.5-0.5B GGUF"
        curl -fL --retry 5 --retry-all-errors --output "$MODEL_LINK.part" \
            "https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf"
        mv "$MODEL_LINK.part" "$MODEL_LINK"
    fi
fi

echo "llama.cpp release $LLAMA_RELEASE ready in $NATIVE_DIR"
