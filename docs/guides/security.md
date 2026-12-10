# Security

This page describes Morph's current security model, known caveats in the current implementation, and the direction for future hardening.

Morph apps are **native desktop binaries**. That gives performance and direct OS access, but it also means security boundaries are different from browser apps.

## Current security model

- **No app sandbox by default.** A Morph app runs with the same OS permissions as the user who launched it.
- **Runtime APIs can reach OS capabilities.** Depending on what the app uses, this includes local file storage (`morphStorage`), network requests (`fetch`), native dialogs (`morphDialog`), clipboard access (`morphClipboard`), and opening external URLs.
- **Build is code execution.** `morph build` / `morph run` generate and compile C++ and invoke local toolchains. Treat project source, build scripts, and native dependencies as trusted code.
- **Compiler checks are safety checks, not a sandbox.** The parser/linter rejects unsupported browser globals and invalid API shapes (for example `localStorage` is rejected; `morphDialog`/`morphStorage` require validated call forms), but this does not confine a built binary.

## Current caveats

These are the important current limitations/caveats to be aware of.

### 1. External URL opening uses a shell command

`WindowManager::openUrl()` currently opens external URLs via `std::system(...)` with a shell command (`xdg-open` / `open` / `start`) (`runtime/cpp/core/window_manager.h`).

- Risk: shell quoting/command-injection risk if an attacker-controlled URL reaches this path.
- Impact: local command execution in the context of the app user.
- Current status: caveat; needs a safe argv-based launcher and strict URL scheme validation.

### 2. `fetch()` is a minimal HTTP client

The runtime `fetch()` implementation (`runtime/cpp/net/net.{h,cpp}`) is intentionally minimal.

- No TLS/HTTPS transport implementation (HTTPS URLs are not handled as real TLS connections).
- No request timeout.
- No response size limit (response body is fully buffered).
- No redirect limit/policy.
- No private-network/localhost restriction (SSRF-style access is possible if app code fetches attacker-controlled URLs).

Treat `fetch()` as a capability: only call trusted endpoints and validate inputs.

### 3. Local storage is per-app file storage

`morphStorage` stores data in a per-app file under the user data directory (`runtime/cpp/core/storage.h`, `docs/api/morphStorage.md`).

- Data is not encrypted by Morph.
- File permissions are created with default OS/filesystem behavior (no explicit restrictive permission hardening).
- `MORPH_STORAGE_DIR` can override the storage base directory (useful for tests/explicit setups; treat as trusted environment configuration).
- App name is sanitized before path use (`morph_config::clean_app_name`), which reduces path-traversal risk from config names.

Do not store secrets in `morphStorage` unless you add your own encryption/threat model.

### 4. Native dialogs use platform APIs

On Linux, `morphDialog` launches `zenity` via `execvp` (argv, no shell), which avoids shell injection from dialog text/options (`runtime/cpp/core/dialog_native_linux.h`). macOS and Windows call AppKit and Win32 directly, so no helper or shell is involved.

- Caveat: Linux helper resolution uses `PATH`; in hostile local environments, PATH hijacking is a general risk.
- Dialogs return user-selected paths/values; the app must still validate and authorize how those paths are used.

### 5. Build/download supply chain surface

Some build/install paths download remote artifacts/tools (for example installer scripts, UPX download, remote CSS/font fetch/cache in build tooling).

- Risk: supply-chain and network trust risk if remote sources are compromised or tampered with.
- Current status: normal for developer tooling, but should be hardened with stronger pinning/checksums/verification.

### 6. Package ecosystem and plugins (future surface)

The future package/plugin ecosystem introduces additional trust boundaries (registry packages, compiler plugins, app runtime sandboxing). The design is documented, but not fully shipped as a store/sandbox runtime.

## Existing mitigations

Current code/docs already include some guardrails:

- **API name/shape checks:** browser globals with incompatible contracts are rejected (`mx-js-global`), and Morph-native APIs use explicit validated surfaces (`morphStorage`, `morphDialog`, etc.).
- **No-shell dialog launch:** `morphDialog` uses direct process exec (`execvp`) on Linux and native OS APIs on macOS/Windows instead of shell evaluation.
- **Storage path sanitization:** app IDs are cleaned to safe filename characters before storage path construction.
- **Storage safety basics:** atomic writes, 1 MiB cap, and corrupt-file fallback to empty store.
- **Build-time CSS fetch uses argv curl invocation:** remote CSS/font fetches are passed as command args (not shell-interpolated strings).

## What we plan to fix / harden

Planned security work (priority order may change):

1. **Safe external URL opening**
   - Replace `std::system` URL launching with argv-safe OS APIs/process spawning.
   - Validate allowed URL schemes (e.g. `https`, `http`, `mailto`) before opening.

2. **Harden `fetch()` runtime**
   - Add real HTTPS/TLS support (or reject HTTPS clearly until supported).
   - Add timeout, max response size, redirect limits, and clearer network errors.
   - Add configurable policy for local/private address access.

3. **Storage hardening**
   - Set restrictive permissions for storage directories/files where supported.
   - Document secure usage patterns (no plaintext secrets by default).

4. **Supply-chain hardening**
   - Pin and verify downloaded build tools/artifacts with checksums/signatures where practical.
   - Keep download paths explicit and auditable.

5. **Security documentation/tests**
   - Expand threat-model docs and add regression tests for security-sensitive runtime behavior.

## Sandbox system (future)

Sandboxing is planned as layered controls (see [Package Ecosystem](../future/tooling/package-ecosystem.md)):

| Layer | Sandboxes what | Control |
|---|---|---|
| `morphc` plugin sandbox | compiler plugins at build time | always on, no toggle |
| `"sandbox": true` | your built app binary | opt-in per project |
| OS / distro packaging | your whole built app | you opt in today (snap, Flatpak, …) |
| Morph app store (future) | every downloaded app, automatically | when the store ships |

### Runtime sandbox (`"sandbox": true`)

Your app binary can ship sandboxed with `"sandbox": true`. This flag is about your app, not the compiler:

```json
// morph.config.json
{
  "sandbox": true
}
```

With `"sandbox": true`, `morph build` generates the platform sandbox confinement for your binary and the app enters it at startup — scoped files, network, devices, and GPU per the profile. The default is `false` (plain binary, today's behavior). Turn it on when you ship to users who will run other people's packages inside your app.

When the future Morph app store ships, every app downloaded from it runs sandboxed automatically regardless of this flag — the user never configures anything. Until the store exists, distro packaging (snap / Flatpak / AppImage / MSIX) is the equivalent outer boundary.

### Compiler plugin sandbox

`morphc` plugins run sandboxed at build time. This layer is planned as always-on with no toggle: a plugin cannot opt out of the build-time sandbox.

### OS / distro packaging

Outer-boundary confinement can come from packaging you choose today: snap, Flatpak, AppImage, or MSIX. This confines the whole built app, not just one API.

### Morph app store (future)

When the Morph app store ships, downloaded apps run sandboxed automatically. That closes the gap between "I trust the app author" and "the app only gets the files, network, devices, and GPU it declared."

Until the runtime sandbox and store model ship, assume Morph apps are unsandboxed native programs and review app permissions/network behavior accordingly.

## Practical guidance for app authors

- Treat URLs, file paths, and fetched data as untrusted input.
- Use `morphStorage` for app state/preferences, not secrets.
- Keep `fetch()` endpoints explicit; avoid passing arbitrary user-controlled URLs to network calls.
- Validate files selected via `morphDialog` before reading/writing.
- Review dependencies/native code before building and shipping.
- When sandboxing becomes available, enable it for apps that run untrusted content or third-party packages.
