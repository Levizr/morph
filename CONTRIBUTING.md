# Contributing to Morph

Morph is in early development. All contributions — code, docs, bug reports, ideas — are welcome.

## Quick Start

```bash
git clone https://github.com/levizr/morph
cd morph
cargo build --workspace
target/debug/morph doctor
```

The entire toolchain is **Rust**. The only Python left in the repo is the translator's fixture-test harness under `tests/translate/` (it drives the built `morph` binary).

## Before You Write Code

1. Read [`CODING_STANDARDS.md`](./CODING_STANDARDS.md). The Rust and C++ naming, formatting, error-handling, and review rules there are binding.
2. Match the surrounding code. Consistency beats personal preference.
3. **Rust:** no `unwrap()`/`expect()` in production paths (`anyhow`/`thiserror`), grouped imports, and `cargo fmt` clean.
4. **C++ (`runtime/cpp`):** C++23, Allman braces, `m_` member prefix, `#pragma once`, `inline constexpr` over `#define`, no raw `new`/`delete` in new code, and feature code inside `#ifdef MORPH_FEATURE_*`.

## Before You Commit

```bash
cargo fmt --all
```

**Check RAM before running tests.** `cargo test --workspace` compiles and links every crate and test binary in parallel; on a low-memory machine that can exhaust RAM and crash the session. Run `free -h` first (see [`CODING_STANDARDS.md` §5.3](./CODING_STANDARDS.md#53-low-memory--low-end-machines)):

- **≥ 16 GiB total and ≥ 8 GiB available:** `cargo test --workspace` is fine.
- **Less than that, or swap already in use:** run the workspace one crate at a time with a single compile job:

  ```bash
  for crate in morph-config morph-cache morph-parser morph-ir morph-codegen morph-build morpher morphc; do
    cargo test -j 1 -p "$crate" || exit 1
  done
  ```

  The single-crate form (`cargo test -j 1 -p morph-parser`) works too, and the same `-j 1` rule applies to clippy. Do not run the fixture sweep concurrently with a cargo build on a low-memory machine.

- Rust must also pass `cargo clippy --all-targets --all-features -- -D warnings` (allow-list in the workspace `Cargo.toml`).
- C++ changes must be `clang-format` clean per `.clang-format`; every affected fixture must compile. The C++ compiler is the linter.

## Verification Is Mandatory

- Never claim a fix works without executing it: rebuild affected fixtures and run them.
- Headless runtime check (no display needed): `<binary> --morph-self-test` must report `0 failures`.
- Full fixture sweep: `./tests/runtime/run-selftests.sh` from the repo root.
- Fixture projects live in `tests/runtime/<name>`; example apps live in `examples/`. Rebuild with `target/debug/morph build --no-upx` from the project directory. Delete a stale binary first when only the compiler changed, because fingerprinting can skip the rebuild.
- A live X server is usually on `:0`; GUI apps can be screenshotted with `import -window <id>` for visual verification.

## Docs Discipline

- User docs live in `docs/` (registry: `docs/docs.registry.json`). Dev internals live in `docs/dev/` (registry: `docs/dev.registry.json`). Future design records live in `docs/future/`.
- Keep the registries in sync when adding or moving pages (slugs, keywords, descriptions).
- Design-record pages under `docs/future/` are the source of truth for planned work. Update their status tables and decision logs when implementation lands.

## Git

- Inspect `git status` and `git diff` before committing. Stage only intended files.
- Never commit secrets, `.morph/`, or build output.
- Use concise commit messages matching the repo style: `feat:`, `fix:`, `docs:`, `style:`, `test:`.
- Do not push unless asked.

## Where to Start

The most impactful areas right now:

| Area | Difficulty | Impact | Guide |
|---|---|---|---|
| **TS→C++ translator coverage** (`crates/morpher/`) | Medium | Broaden supported JS surface (built-ins, arrays/objects in UI logic) | [Morpher Internals](docs/dev/morpher-internals.md) |
| **CSS Style Resolver** (`crates/morph-parser/` CSS side) | Medium | Full cascade + selector matching at runtime | [Repo Map](docs/dev/repo-map.md) |
| **Dev-mode hot reload + IPC** (`crates/morphc/src/commands/dev.rs`) | Medium | Most-used developer surface | [Repo Map](docs/dev/repo-map.md) |
| **Forge tile pool** (`runtime/renderers/forge/`) | Hard | Content-keyed tile caching, LRU budget, scroll-shift remap | [Repo Map](docs/dev/repo-map.md) |
| **Tests** | Easy | Increase coverage (especially layout, JS→C++, C++ runtime) | [Testing Guide](docs/guides/testing.md) |
| **Bug fixes** | Varies | Any open issue | — |

## Pull Request Process

1. Open an issue first for significant changes so we can align on design.
2. Keep PRs focused — one feature or fix per PR.
3. Add or update tests (`crates/*/` unit tests, `tests/translate/fixtures/` for morpher).
4. Run the verification commands above. `cargo test -j 1 --workspace` is acceptable on machines with enough RAM; otherwise use the crate loop.
5. Update docs if changing a public API or pipeline behavior.
6. Mention in the PR description what is working and what is still TODO.

## Project Board

See the [Current Status](./README.md#current-status-v050) section in the README for a breakdown of what is implemented, stubbed, and missing.
